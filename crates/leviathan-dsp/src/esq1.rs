// SPDX-License-Identifier: BSD-3-Clause
//! Clean-room `#![no_std]` Ensoniq ESQ-1 inspired hybrid digital-wave / analog-filter
//! synthesis engine: three 8-bit wavetable oscillators, an authored four-pole
//! nonlinear filter approximation, four envelopes, and equal-power stereo pan.
//!
//! Authored from published component datasheets and user manuals (Ensoniq ES5503 DOC ERS,
//! Curtis Electromusic CEM3378/3379 datasheet, and 1986 ESQ-1 Musician's Manual) with
//! 32 procedurally synthesized `i8` wavetables in `.rodata`. Zero proprietary ROM dumps,
//! `AGPL-3.0`, `LGPL-2.1`, or `GPL-3.0` inputs. Hardware parity has not been established.

use core::f32::consts::PI;

/// Number of tracker macro parameters (`leviathan_core::SOUND_PARAMS`).
pub const ESQ1_TRACKER_PARAMS: usize = 8;
/// Number of voices in the full right-screen `PatchModule::Esq1Voice` polyphonic engine.
pub const ESQ1_POLY_VOICES: usize = 8;
/// Number of clean-room 8-bit wavetables in `.rodata`.
pub const NUM_ESQ1_WAVES: usize = 32;
/// Samples per single-cycle clean-room wavetable (`T2..T0 = 000` 256-byte page).
pub const WAVE_LEN: usize = 256;
/// Authored oscillator clock retained from the supplied model; not a measured
/// ESQ-1 clock/timing equivalence claim.
pub const DOC_SAMPLE_RATE_HZ: f32 = 26_315.79_f32;

pub const DEFAULT_MACROS: [f32; ESQ1_TRACKER_PARAMS] = [0.5, 0.2, 0.0, 0.5, 0.25, 0.5, 0.5, 0.5];

#[inline]
fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

#[inline]
fn host_rate(rate: f32) -> f32 {
    finite_or(rate, 48_000.0_f32).clamp(8_000.0_f32, 768_000.0_f32)
}

// ============================================================================
// 1. `#![no_std]` Math & Nonlinearity Primitives (Zero `libm` / `std`)
// ============================================================================

#[inline]
fn flush_subnormal(x: f32) -> f32 {
    if x.abs() < 1.0e-20_f32 {
        0.0_f32
    } else {
        x
    }
}

#[inline]
pub fn fast_tanh(x: f32) -> f32 {
    // This rational approximation reaches exactly +/-1 at +/-3, then would
    // exceed it. Saturate there, and recover safely from a nonfinite input.
    let x = if x.is_nan() {
        0.0_f32
    } else {
        x.clamp(-3.0_f32, 3.0_f32)
    };
    let x2 = x * x;
    (x * (27.0_f32 + x2) / (27.0_f32 + 9.0_f32 * x2)).clamp(-1.0_f32, 1.0_f32)
}

#[inline]
fn fast_exp2(x: f32) -> f32 {
    let x = finite_or(x, 0.0_f32).clamp(-20.0_f32, 20.0_f32);
    let ip = if x >= 0.0_f32 {
        x as i32
    } else {
        let i = x as i32;
        if (i as f32) != x {
            i - 1
        } else {
            i
        }
    };
    let f = x - (ip as f32);
    // Sixth-order Taylor polynomial for 2^f on [0, 1). Keeping the extra
    // terms avoids the audible interval error of the supplied fourth order.
    let p = 1.0_f32
        + f * (0.693_147_2_f32
            + f * (0.240_226_5_f32
                + f * (0.055_504_11_f32
                    + f * (0.009_618_13_f32
                        + f * (0.001_333_355_8_f32 + f * 0.000_154_035_3_f32)))));
    let bits = ((ip + 127) as u32) << 23;
    f32::from_bits(bits) * p
}

#[inline]
pub fn midi_note_to_hz(note: f32) -> f32 {
    if !note.is_finite() {
        return 0.0_f32;
    }
    440.0_f32 * fast_exp2((note - 69.0_f32) * (1.0_f32 / 12.0_f32))
}

#[inline]
pub fn v_oct_to_hz_c4(voct: f32) -> f32 {
    261.625_58_f32 * fast_exp2(finite_or(voct, 0.0_f32).clamp(-6.0_f32, 6.0_f32))
}

#[inline]
fn pan_gains(pan: f32) -> [f32; 2] {
    fn quarter_sine(x: f32) -> f32 {
        let x2 = x * x;
        (x * (1.0_f32
            + x2 * (-1.0_f32 / 6.0_f32
                + x2 * (1.0_f32 / 120.0_f32
                    + x2 * (-1.0_f32 / 5_040.0_f32 + x2 * (1.0_f32 / 362_880.0_f32))))))
            .clamp(0.0_f32, 1.0_f32)
    }
    let position = 0.5_f32 * (pan.clamp(-1.0_f32, 1.0_f32) + 1.0_f32);
    [
        quarter_sine((1.0_f32 - position) * (PI * 0.5_f32)),
        quarter_sine(position * (PI * 0.5_f32)),
    ]
}

#[inline]
fn next_lfsr(state: &mut u32) -> i8 {
    let mut s = if *state == 0 { 0xE550_3D0C } else { *state };
    s ^= s << 13;
    s ^= s >> 17;
    s ^= s << 5;
    *state = s;
    ((s >> 24) as u8) as i8
}

// ============================================================================
// 2. Compile-Time Clean-Room 32-Waveform `.rodata` Synthesis (`0 B` in Rack)
// ============================================================================

/// Clean-room 32-slot waveform roster matching the 1986 ESQ-1 wave categories.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WaveId {
    #[default]
    Saw = 0,
    Bell = 1,
    Sine = 2,
    Square = 3,
    Pulse = 4,
    Noise1 = 5,
    Noise2 = 6,
    Noise3 = 7,
    Bass = 8,
    Piano = 9,
    ElPno = 10,
    Voice1 = 11,
    Voice2 = 12,
    Kick = 13,
    Reed = 14,
    Organ = 15,
    Synth1 = 16,
    Synth2 = 17,
    Synth3 = 18,
    Formt1 = 19,
    Formt2 = 20,
    Formt3 = 21,
    Formt4 = 22,
    Formt5 = 23,
    Pulse2 = 24,
    Sqr2 = 25,
    FourOcts = 26,
    Prime = 27,
    Bass2 = 28,
    EPno2 = 29,
    Octave = 30,
    OctFifth = 31,
}

impl WaveId {
    pub const ALL: [Self; NUM_ESQ1_WAVES] = [
        Self::Saw,
        Self::Bell,
        Self::Sine,
        Self::Square,
        Self::Pulse,
        Self::Noise1,
        Self::Noise2,
        Self::Noise3,
        Self::Bass,
        Self::Piano,
        Self::ElPno,
        Self::Voice1,
        Self::Voice2,
        Self::Kick,
        Self::Reed,
        Self::Organ,
        Self::Synth1,
        Self::Synth2,
        Self::Synth3,
        Self::Formt1,
        Self::Formt2,
        Self::Formt3,
        Self::Formt4,
        Self::Formt5,
        Self::Pulse2,
        Self::Sqr2,
        Self::FourOcts,
        Self::Prime,
        Self::Bass2,
        Self::EPno2,
        Self::Octave,
        Self::OctFifth,
    ];

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        Self::ALL[(v as usize) & 31]
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Saw => "SAW",
            Self::Bell => "BELL",
            Self::Sine => "SINE",
            Self::Square => "SQUARE",
            Self::Pulse => "PULSE",
            Self::Noise1 => "NOISE 1",
            Self::Noise2 => "NOISE 2",
            Self::Noise3 => "NOISE 3",
            Self::Bass => "BASS",
            Self::Piano => "PIANO",
            Self::ElPno => "EL PNO",
            Self::Voice1 => "VOICE 1",
            Self::Voice2 => "VOICE 2",
            Self::Kick => "KICK",
            Self::Reed => "REED",
            Self::Organ => "ORGAN",
            Self::Synth1 => "SYNTH 1",
            Self::Synth2 => "SYNTH 2",
            Self::Synth3 => "SYNTH 3",
            Self::Formt1 => "FORMT 1",
            Self::Formt2 => "FORMT 2",
            Self::Formt3 => "FORMT 3",
            Self::Formt4 => "FORMT 4",
            Self::Formt5 => "FORMT 5",
            Self::Pulse2 => "PULSE 2",
            Self::Sqr2 => "SQR 2",
            Self::FourOcts => "4 OCTS",
            Self::Prime => "PRIME",
            Self::Bass2 => "BASS 2",
            Self::EPno2 => "E PNO 2",
            Self::Octave => "OCTAVE",
            Self::OctFifth => "OCT+5",
        }
    }
}

#[inline]
const fn const_sin_turns(turns: f32) -> f32 {
    let mut t = turns - ((turns as i32) as f32);
    if t < 0.0_f32 {
        t += 1.0_f32;
    }
    let oct_f = t * 8.0_f32;
    let oct = (oct_f as u32) & 7;
    let frac = oct_f - (oct as f32);
    let u = if (oct & 1) != 0 { frac - 1.0_f32 } else { frac };
    let x = u * (PI * 0.25_f32);
    let x2 = x * x;
    let s = x * (1.0_f32 - x2 * (0.166_666_67_f32 - x2 * 0.008_333_331_f32));
    let c = 1.0_f32 - x2 * (0.5_f32 - x2 * 0.041_666_664_f32);
    match oct {
        0 => s,
        1 | 2 => c,
        3 | 4 => -s,
        5 | 6 => -c,
        _ => s,
    }
}

#[inline]
const fn quant_i8(v: f32) -> i8 {
    let c = if v > 1.0_f32 {
        1.0_f32
    } else if v < -1.0_f32 {
        -1.0_f32
    } else {
        v
    };
    let scaled = c * 127.0_f32;
    if scaled >= 0.0_f32 {
        (scaled + 0.5_f32) as i8
    } else {
        (scaled - 0.5_f32) as i8
    }
}

const fn build_wave_tables() -> [[i8; WAVE_LEN]; NUM_ESQ1_WAVES] {
    let mut tables = [[0i8; WAVE_LEN]; NUM_ESQ1_WAVES];
    let primes: [u32; 9] = [1, 2, 3, 5, 7, 11, 13, 17, 19];

    let mut w = 0usize;
    while w < NUM_ESQ1_WAVES {
        let mut raw = [0.0_f32; WAVE_LEN];
        let mut peak = 1.0e-4_f32;
        let mut rng = 0x9E37_79B9u32 ^ ((w as u32).wrapping_mul(0x45D9_F3B));
        let mut lp_state = 0.0_f32;

        let mut i = 0usize;
        while i < WAVE_LEN {
            let ph = (i as f32) / (WAVE_LEN as f32);
            let s = match w {
                // 0: SAW (20-harmonic band-controlled digital saw)
                0 => {
                    let mut acc = 0.0_f32;
                    let mut h = 1u32;
                    while h <= 20 {
                        acc += const_sin_turns(ph * (h as f32)) / (h as f32);
                        h += 1;
                    }
                    acc
                }
                // 1: BELL (FM-like metallic partial cluster: 1, 3, 4, 7, 9, 11, 14)
                1 => {
                    const_sin_turns(ph) * 0.70_f32
                        + const_sin_turns(ph * 3.0_f32) * 0.45_f32
                        + const_sin_turns(ph * 4.0_f32) * 0.35_f32
                        + const_sin_turns(ph * 7.0_f32) * 0.50_f32
                        + const_sin_turns(ph * 9.0_f32) * 0.32_f32
                        + const_sin_turns(ph * 11.0_f32) * 0.25_f32
                        + const_sin_turns(ph * 14.0_f32) * 0.18_f32
                }
                // 2: SINE
                2 => const_sin_turns(ph),
                // 3: SQUARE (odd harmonics 1..23)
                3 => {
                    let mut acc = 0.0_f32;
                    let mut h = 1u32;
                    while h <= 23 {
                        acc += const_sin_turns(ph * (h as f32)) / (h as f32);
                        h += 2;
                    }
                    acc
                }
                // 4: PULSE (signature bright sizzly ESQ-1 high-harmonic comb)
                4 => {
                    let mut acc = 0.0_f32;
                    let mut h = 1u32;
                    while h <= 28 {
                        let tilt = 0.45_f32 + 0.55_f32 * ((h as f32) / 28.0_f32);
                        acc += const_sin_turns(ph * (h as f32) + 0.08_f32)
                            * (tilt / (1.5_f32 + 0.22_f32 * (h as f32)));
                        h += 1;
                    }
                    acc
                }
                // 5: NOISE 1 (low-pass filtered stepped digital noise)
                5 => {
                    rng ^= rng << 13;
                    rng ^= rng >> 17;
                    rng ^= rng << 5;
                    let wn = (((rng >> 16) as i16) as f32) / 32_768.0_f32;
                    lp_state += 0.24_f32 * (wn - lp_state);
                    lp_state
                }
                // 6: NOISE 2 (bright looped white noise page)
                6 => {
                    rng ^= rng << 13;
                    rng ^= rng >> 17;
                    rng ^= rng << 5;
                    (((rng >> 16) as i16) as f32) / 32_768.0_f32
                }
                // 7: NOISE 3 (64-sample metallic 4x periodic LFSR clang)
                7 => {
                    let sub = i & 63;
                    let mut sr =
                        0xACE1_1986u32.wrapping_add((sub as u32).wrapping_mul(0x9E37_79B9));
                    sr ^= sr << 13;
                    sr ^= sr >> 17;
                    sr ^= sr << 5;
                    (((sr >> 16) as i16) as f32) / 32_768.0_f32
                }
                // 8: BASS (warm picked electric bass fundamental + 2nd/3rd/5th)
                8 => {
                    const_sin_turns(ph) * 1.0_f32
                        + const_sin_turns(ph * 2.0_f32 + 0.12_f32) * 0.62_f32
                        + const_sin_turns(ph * 3.0_f32) * 0.34_f32
                        + const_sin_turns(ph * 4.0_f32) * 0.14_f32
                        + const_sin_turns(ph * 5.0_f32) * 0.08_f32
                }
                // 9: PIANO (acoustic string harmonic profile with 7th-partial dip)
                9 => {
                    let mut acc = 0.0_f32;
                    let mut h = 1u32;
                    while h <= 16 {
                        if h != 7 && h != 14 {
                            acc += const_sin_turns(ph * (h as f32)) / ((h as f32) * 0.85_f32);
                        }
                        h += 1;
                    }
                    acc
                }
                // 10: EL PNO (tine + fundamental Rhodes/DX-inspired cycle)
                10 => {
                    const_sin_turns(ph) * 1.0_f32
                        + const_sin_turns(ph * 2.0_f32) * 0.28_f32
                        + const_sin_turns(ph * 3.0_f32) * 0.14_f32
                        + const_sin_turns(ph * 6.0_f32) * 0.26_f32
                        + const_sin_turns(ph * 12.0_f32) * 0.11_f32
                }
                // 11: VOICE 1 ("Ah" dual-formant around H3..H5 and H9..H11)
                11 => {
                    const_sin_turns(ph) * 0.55_f32
                        + const_sin_turns(ph * 3.0_f32) * 0.65_f32
                        + const_sin_turns(ph * 4.0_f32) * 0.85_f32
                        + const_sin_turns(ph * 5.0_f32) * 0.50_f32
                        + const_sin_turns(ph * 9.0_f32) * 0.30_f32
                        + const_sin_turns(ph * 10.0_f32) * 0.35_f32
                }
                // 12: VOICE 2 ("Ee" nasal throat + high-formant H2 + H12..H15)
                12 => {
                    const_sin_turns(ph) * 0.75_f32
                        + const_sin_turns(ph * 2.0_f32) * 0.80_f32
                        + const_sin_turns(ph * 11.0_f32) * 0.28_f32
                        + const_sin_turns(ph * 13.0_f32) * 0.42_f32
                        + const_sin_turns(ph * 14.0_f32) * 0.36_f32
                        + const_sin_turns(ph * 15.0_f32) * 0.20_f32
                }
                // 13: KICK (chirped transient single-cycle punch)
                13 => {
                    let sweep = ph * (1.0_f32 + 3.0_f32 * (1.0_f32 - ph) * (1.0_f32 - ph));
                    const_sin_turns(sweep) * (1.0_f32 - 0.45_f32 * ph)
                }
                // 14: REED (odd-dominant alto reed + 2nd/4th body)
                14 => {
                    const_sin_turns(ph) * 0.90_f32
                        + const_sin_turns(ph * 2.0_f32) * 0.35_f32
                        + const_sin_turns(ph * 3.0_f32) * 0.82_f32
                        + const_sin_turns(ph * 4.0_f32) * 0.22_f32
                        + const_sin_turns(ph * 5.0_f32) * 0.60_f32
                        + const_sin_turns(ph * 7.0_f32) * 0.42_f32
                        + const_sin_turns(ph * 9.0_f32) * 0.24_f32
                }
                // 15: ORGAN (drawbar 16' + 8' + 5 1/3' + 4' + 2 2/3' + 2' + 1')
                15 => {
                    const_sin_turns(ph) * 0.90_f32
                        + const_sin_turns(ph * 2.0_f32) * 0.85_f32
                        + const_sin_turns(ph * 3.0_f32) * 0.65_f32
                        + const_sin_turns(ph * 4.0_f32) * 0.70_f32
                        + const_sin_turns(ph * 6.0_f32) * 0.45_f32
                        + const_sin_turns(ph * 8.0_f32) * 0.50_f32
                        + const_sin_turns(ph * 16.0_f32) * 0.30_f32
                }
                // 16: SYNTH 1 (1st, 2nd, and every 3rd harmonic per IM Oct 86 spec)
                16 => {
                    let mut acc = const_sin_turns(ph) + 0.65_f32 * const_sin_turns(ph * 2.0_f32);
                    let mut h = 3u32;
                    while h <= 24 {
                        acc += const_sin_turns(ph * (h as f32)) / (0.8_f32 + 0.35_f32 * (h as f32));
                        h += 3;
                    }
                    acc
                }
                // 17: SYNTH 2 (1st, 4th, and every 3rd harmonic: 1, 4, 7, 10, 13, 16, 19)
                17 => {
                    let mut acc = 0.0_f32;
                    let mut h = 1u32;
                    while h <= 22 {
                        acc += const_sin_turns(ph * (h as f32)) / (0.7_f32 + 0.30_f32 * (h as f32));
                        h += 3;
                    }
                    acc
                }
                // 18: SYNTH 3 (every prime harmonic, weighted 1/sqrt-like)
                18 => {
                    let mut acc = 0.0_f32;
                    let mut p_idx = 0usize;
                    while p_idx < primes.len() {
                        let h = primes[p_idx] as f32;
                        acc += const_sin_turns(ph * h) / (0.6_f32 + 0.32_f32 * h);
                        p_idx += 1;
                    }
                    acc
                }
                // 19..=23: FORMT 1..5 (five resonant harmonic peaks at H3, H5, H7, H10, H14)
                19..=23 => {
                    let centers: [f32; 5] = [3.0_f32, 5.0_f32, 7.0_f32, 10.0_f32, 14.0_f32];
                    let c_h = centers[w - 19];
                    let mut acc = const_sin_turns(ph) * 0.30_f32;
                    let mut h = 1u32;
                    while h <= 22 {
                        let d = (h as f32) - c_h;
                        let w_bell = 1.0_f32 / (1.0_f32 + d * d * 0.65_f32);
                        acc += const_sin_turns(ph * (h as f32)) * w_bell;
                        h += 1;
                    }
                    acc
                }
                // 24: PULSE 2 (band-limited 20% narrow pulse, 12 harmonics)
                24 => {
                    let mut acc = 0.0_f32;
                    let mut h = 1u32;
                    while h <= 12 {
                        let coeff = const_sin_turns(0.20_f32 * (h as f32)) / (h as f32);
                        acc += coeff * const_sin_turns(ph * (h as f32) + 0.25_f32);
                        h += 1;
                    }
                    acc
                }
                // 25: SQR 2 (band-limited 11-harmonic warm square)
                25 => {
                    let mut acc = 0.0_f32;
                    let mut h = 1u32;
                    while h <= 11 {
                        acc += const_sin_turns(ph * (h as f32)) / (h as f32);
                        h += 2;
                    }
                    acc
                }
                // 26: 4 OCTS (stacked octaves H1 + H2 + H4 + H8)
                26 => {
                    const_sin_turns(ph)
                        + const_sin_turns(ph * 2.0_f32) * 0.85_f32
                        + const_sin_turns(ph * 4.0_f32) * 0.72_f32
                        + const_sin_turns(ph * 8.0_f32) * 0.58_f32
                }
                // 27: PRIME (flat equal-energy prime harmonic clang)
                27 => {
                    let mut acc = 0.0_f32;
                    let mut p_idx = 0usize;
                    while p_idx < primes.len() {
                        acc += const_sin_turns(ph * (primes[p_idx] as f32));
                        p_idx += 1;
                    }
                    acc
                }
                // 28: BASS 2 (band-limited synth bass, harmonics 1..8)
                28 => {
                    let mut acc = 0.0_f32;
                    let mut h = 1u32;
                    while h <= 8 {
                        acc += const_sin_turns(ph * (h as f32)) / (0.6_f32 + 0.55_f32 * (h as f32));
                        h += 1;
                    }
                    acc
                }
                // 29: E PNO 2 / GUIDO (12-harmonic vocal/bell spectrum)
                29 => {
                    let weights: [f32; 12] = [
                        0.85_f32, 0.45_f32, 0.70_f32, 0.60_f32, 0.38_f32, 0.52_f32, 0.25_f32,
                        0.40_f32, 0.32_f32, 0.22_f32, 0.16_f32, 0.12_f32,
                    ];
                    let mut acc = 0.0_f32;
                    let mut h = 0usize;
                    while h < 12 {
                        acc += weights[h] * const_sin_turns(ph * ((h + 1) as f32));
                        h += 1;
                    }
                    acc
                }
                // 30: OCTAVE (fundamental + octave H1 + H2)
                30 => const_sin_turns(ph) + const_sin_turns(ph * 2.0_f32) * 0.92_f32,
                // 31: OCT+5 (fundamental + octave + fifth: H1 + H2 + H3)
                _ => {
                    const_sin_turns(ph)
                        + const_sin_turns(ph * 2.0_f32) * 0.80_f32
                        + const_sin_turns(ph * 3.0_f32) * 0.78_f32
                }
            };
            raw[i] = s;
            let a = if s >= 0.0_f32 { s } else { -s };
            if a > peak {
                peak = a;
            }
            i += 1;
        }

        let inv_peak = 0.96_f32 / peak;
        let mut j = 0usize;
        while j < WAVE_LEN {
            tables[w][j] = quant_i8(raw[j] * inv_peak);
            j += 1;
        }
        w += 1;
    }
    tables
}

/// Static `.rodata` bank of all 32 clean-room 8-bit ESQ-1 waveforms (`8,192` B total).
pub static ESQ1_WAVE_ROM: [[i8; WAVE_LEN]; NUM_ESQ1_WAVES] = build_wave_tables();

// ============================================================================
// 3. Packed 96-Byte Hardware-Scale Register Bank (`Esq1Patch`)
// ============================================================================

/// 4-bit ESQ-1 modulation bus source (`0..=15`, packed two per byte via `pack_srcs`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModSrc {
    #[default]
    Off = 0,
    Lfo1 = 1,
    Lfo2 = 2,
    Lfo3 = 3,
    Env1 = 4,
    Env2 = 5,
    Env3 = 6,
    Env4 = 7,
    Vel = 8,
    Vel2 = 9,
    Kybd = 10,
    Kybd2 = 11,
    Wheel = 12,
    Pedal = 13,
    /// External controller mapped directly to Leviathan's live Harriot `ByteBus` word.
    XCtrl = 14,
    Press = 15,
}

impl ModSrc {
    pub const ALL: [Self; 16] = [
        Self::Off,
        Self::Lfo1,
        Self::Lfo2,
        Self::Lfo3,
        Self::Env1,
        Self::Env2,
        Self::Env3,
        Self::Env4,
        Self::Vel,
        Self::Vel2,
        Self::Kybd,
        Self::Kybd2,
        Self::Wheel,
        Self::Pedal,
        Self::XCtrl,
        Self::Press,
    ];

    #[inline]
    pub const fn from_nibble(n: u8) -> Self {
        Self::ALL[(n & 0x0F) as usize]
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Lfo1 => "LFO 1",
            Self::Lfo2 => "LFO 2",
            Self::Lfo3 => "LFO 3",
            Self::Env1 => "ENV 1",
            Self::Env2 => "ENV 2",
            Self::Env3 => "ENV 3",
            Self::Env4 => "ENV 4",
            Self::Vel => "Velocity",
            Self::Vel2 => "Velocity squared",
            Self::Kybd => "Keyboard",
            Self::Kybd2 => "Keyboard upper",
            Self::Wheel => "Wheel",
            Self::Pedal => "Pedal",
            Self::XCtrl => "ByteBus",
            Self::Press => "Pressure",
        }
    }
}

#[inline]
pub const fn pack_srcs(m1: ModSrc, m2: ModSrc) -> u8 {
    ((m1 as u8) << 4) | ((m2 as u8) & 0x0F)
}

#[inline]
pub const fn unpack_srcs(byte: u8) -> (ModSrc, ModSrc) {
    (
        ModSrc::from_nibble(byte >> 4),
        ModSrc::from_nibble(byte & 0x0F),
    )
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LfoWave {
    #[default]
    Triangle = 0,
    Sawtooth = 1,
    Square = 2,
    Noise = 3,
}

impl LfoWave {
    pub const ALL: [Self; 4] = [Self::Triangle, Self::Sawtooth, Self::Square, Self::Noise];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Triangle => "Triangle",
            Self::Sawtooth => "Saw",
            Self::Square => "Square",
            Self::Noise => "Noise",
        }
    }

    #[inline]
    pub const fn from_bits(b: u8) -> Self {
        match b & 0x03 {
            0 => Self::Triangle,
            1 => Self::Sawtooth,
            2 => Self::Square,
            _ => Self::Noise,
        }
    }
}

pub const MODE_SYNC: u8 = 1 << 0;
pub const MODE_AM: u8 = 1 << 1;
pub const MODE_MONO: u8 = 1 << 2;
pub const MODE_ENV_RESET: u8 = 1 << 3;
pub const MODE_OSC_RESET: u8 = 1 << 4;
pub const MODE_CYCLE: u8 = 1 << 5;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OscRegs {
    pub oct: i8,
    pub semi: i8,
    pub fine: u8,
    pub wave: u8,
    pub mod_srcs: u8,
    pub mod1_depth: i8,
    pub mod2_depth: i8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DcaRegs {
    pub level_en: u8,
    pub mod_srcs: u8,
    pub mod1_depth: i8,
    pub mod2_depth: i8,
}

impl DcaRegs {
    #[inline]
    pub const fn new(enabled: bool, level: u8, m1: ModSrc, d1: i8, m2: ModSrc, d2: i8) -> Self {
        let en_bit = if enabled { 0x80 } else { 0x00 };
        Self {
            level_en: en_bit | (level & 0x3F),
            mod_srcs: pack_srcs(m1, m2),
            mod1_depth: d1,
            mod2_depth: d2,
        }
    }

    #[inline]
    pub const fn enabled(self) -> bool {
        (self.level_en & 0x80) != 0
    }

    #[inline]
    pub const fn level(self) -> u8 {
        self.level_en & 0x3F
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilterPanRegs {
    pub cutoff: u8,
    pub reso: u8,
    pub key_track: u8,
    pub filt_srcs: u8,
    pub mod1_depth: i8,
    pub mod2_depth: i8,
    pub dca4_env4: u8,
    pub pan: u8,
    pub pan_mod_src: u8,
    pub pan_mod_amt: i8,
    pub mode_bits: u8,
    pub glide: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LfoRegs {
    pub freq: u8,
    pub l1: u8,
    pub l2: u8,
    pub delay: u8,
    pub cfg: u8,
}

impl LfoRegs {
    #[inline]
    pub const fn new(
        freq: u8,
        l1: u8,
        l2: u8,
        delay: u8,
        wave: LfoWave,
        reset: bool,
        humanize: bool,
        mod_src: ModSrc,
    ) -> Self {
        let cfg = ((wave as u8) << 6)
            | (if reset { 1 << 5 } else { 0 })
            | (if humanize { 1 << 4 } else { 0 })
            | ((mod_src as u8) & 0x0F);
        Self {
            freq,
            l1,
            l2,
            delay,
            cfg,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvRegs {
    pub l1: i8,
    pub l2: i8,
    pub l3: i8,
    pub r1: u8,
    pub r2: u8,
    pub r3: u8,
    pub r4: u8,
    pub lvl_vel: u8,
    pub atk_vel_kbd: u8,
}

impl EnvRegs {
    #[inline]
    pub const fn new(
        l1: i8,
        l2: i8,
        l3: i8,
        r1: u8,
        r2: u8,
        r3: u8,
        r4: u8,
        lvl_vel: u8,
        vel_atk: u8,
        kbd_dk: u8,
    ) -> Self {
        Self {
            l1,
            l2,
            l3,
            r1,
            r2,
            r3,
            r4,
            lvl_vel,
            atk_vel_kbd: ((vel_atk & 0x0F) << 4) | (kbd_dk & 0x0F),
        }
    }
}

/// Compact ESQ-1-inspired voice patch (`96` bytes exact).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Esq1Patch {
    pub oscs: [OscRegs; 3],
    pub dcas: [DcaRegs; 3],
    pub filt: FilterPanRegs,
    pub lfos: [LfoRegs; 3],
    pub envs: [EnvRegs; 4],
}

const _: () = assert!(core::mem::size_of::<Esq1Patch>() == 96);

impl Default for Esq1Patch {
    fn default() -> Self {
        Esq1Preset::SizzlyPulseBass.patch()
    }
}

impl Esq1Patch {
    #[inline]
    pub fn sanitized(mut self) -> Self {
        for o in &mut self.oscs {
            o.oct = o.oct.clamp(-3, 3);
            o.semi = o.semi.clamp(0, 11);
            o.fine = o.fine.min(31);
            o.wave &= 31;
            o.mod1_depth = o.mod1_depth.clamp(-63, 63);
            o.mod2_depth = o.mod2_depth.clamp(-63, 63);
        }
        for d in &mut self.dcas {
            d.level_en = (d.level_en & 0x80) | ((d.level_en & 0x7F).min(63));
            d.mod1_depth = d.mod1_depth.clamp(-63, 63);
            d.mod2_depth = d.mod2_depth.clamp(-63, 63);
        }
        self.filt.cutoff = self.filt.cutoff.min(127);
        self.filt.reso = self.filt.reso.min(31);
        self.filt.key_track = self.filt.key_track.min(63);
        self.filt.mod1_depth = self.filt.mod1_depth.clamp(-63, 63);
        self.filt.mod2_depth = self.filt.mod2_depth.clamp(-63, 63);
        self.filt.dca4_env4 = self.filt.dca4_env4.min(63);
        self.filt.pan = self.filt.pan.min(15);
        self.filt.pan_mod_src &= 0x0F;
        self.filt.pan_mod_amt = self.filt.pan_mod_amt.clamp(-63, 63);
        self.filt.mode_bits &=
            MODE_SYNC | MODE_AM | MODE_MONO | MODE_ENV_RESET | MODE_OSC_RESET | MODE_CYCLE;
        self.filt.glide = self.filt.glide.min(63);
        for l in &mut self.lfos {
            l.freq = l.freq.min(63);
            l.l1 = l.l1.min(63);
            l.l2 = l.l2.min(63);
            l.delay = l.delay.min(63);
        }
        for e in &mut self.envs {
            e.l1 = e.l1.clamp(-63, 63);
            e.l2 = e.l2.clamp(-63, 63);
            e.l3 = e.l3.clamp(-63, 63);
            e.r1 = e.r1.min(63);
            e.r2 = e.r2.min(63);
            e.r3 = e.r3.min(63);
            e.r4 = e.r4.min(63);
            e.lvl_vel = e.lvl_vel.min(63);
        }
        self
    }

    pub fn is_valid(&self) -> bool {
        *self == self.sanitized()
    }
}

// ============================================================================
// 4. Authored Clean-Room ESQ-1 Presets (`Esq1Preset`)
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Esq1Preset {
    #[default]
    SizzlyPulseBass,
    AmBellEpiano,
    TornFormantSync,
    CurtisBrassPad,
    GuidoChoir,
    MiamiSimmonsTom,
    ByteBusXCtrlMatrix,
    PrimeOctavePluck,
}

impl Esq1Preset {
    pub const ALL: [Self; 8] = [
        Self::SizzlyPulseBass,
        Self::AmBellEpiano,
        Self::TornFormantSync,
        Self::CurtisBrassPad,
        Self::GuidoChoir,
        Self::MiamiSimmonsTom,
        Self::ByteBusXCtrlMatrix,
        Self::PrimeOctavePluck,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::SizzlyPulseBass => "Sizzly PULSE Bass",
            Self::AmBellEpiano => "AM Bell E-Piano",
            Self::TornFormantSync => "Torn Formant Sync",
            Self::CurtisBrassPad => "Curtis 3379 Brass Pad",
            Self::GuidoChoir => "Guido 8-Bit Choir",
            Self::MiamiSimmonsTom => "Miami Sync Drum",
            Self::ByteBusXCtrlMatrix => "ByteBus XCtrl Matrix",
            Self::PrimeOctavePluck => "Prime Octave Pluck",
        }
    }

    pub const fn patch(self) -> Esq1Patch {
        let idle_env = EnvRegs::new(63, 48, 40, 0, 24, 30, 20, 16, 4, 4);
        let idle_lfo = LfoRegs::new(18, 0, 12, 22, LfoWave::Triangle, false, true, ModSrc::Wheel);
        match self {
            Self::SizzlyPulseBass => Esq1Patch {
                oscs: [
                    OscRegs {
                        oct: -1,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Pulse as u8,
                        mod_srcs: pack_srcs(ModSrc::Lfo1, ModSrc::Off),
                        mod1_depth: 2,
                        mod2_depth: 0,
                    },
                    OscRegs {
                        oct: -1,
                        semi: 0,
                        fine: 4,
                        wave: WaveId::Saw as u8,
                        mod_srcs: pack_srcs(ModSrc::Env1, ModSrc::Off),
                        mod1_depth: 3,
                        mod2_depth: 0,
                    },
                    OscRegs {
                        oct: -2,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Bass as u8,
                        mod_srcs: 0,
                        mod1_depth: 0,
                        mod2_depth: 0,
                    },
                ],
                dcas: [
                    DcaRegs::new(true, 60, ModSrc::Off, 0, ModSrc::Off, 0),
                    DcaRegs::new(true, 52, ModSrc::Off, 0, ModSrc::Off, 0),
                    DcaRegs::new(true, 46, ModSrc::Vel, 14, ModSrc::Off, 0),
                ],
                filt: FilterPanRegs {
                    cutoff: 34,
                    reso: 14,
                    key_track: 32,
                    filt_srcs: pack_srcs(ModSrc::Env2, ModSrc::Vel2),
                    mod1_depth: 48,
                    mod2_depth: 22,
                    dca4_env4: 63,
                    pan: 8,
                    pan_mod_src: ModSrc::Lfo2 as u8,
                    pan_mod_amt: 8,
                    mode_bits: MODE_ENV_RESET,
                    glide: 6,
                },
                lfos: [
                    LfoRegs::new(20, 4, 14, 18, LfoWave::Triangle, false, true, ModSrc::Off),
                    LfoRegs::new(9, 10, 18, 8, LfoWave::Triangle, false, true, ModSrc::Off),
                    idle_lfo,
                ],
                envs: [
                    EnvRegs::new(42, 0, 0, 0, 10, 14, 12, 24, 6, 6),
                    EnvRegs::new(63, 22, 10, 1, 22, 34, 18, 28, 8, 8),
                    idle_env,
                    EnvRegs::new(63, 56, 48, 0, 18, 28, 16, 20, 4, 5),
                ],
            },
            Self::AmBellEpiano => Esq1Patch {
                oscs: [
                    OscRegs {
                        oct: 0,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Sine as u8,
                        mod_srcs: 0,
                        mod1_depth: 0,
                        mod2_depth: 0,
                    },
                    OscRegs {
                        oct: 1,
                        semi: 7,
                        fine: 3,
                        wave: WaveId::Bell as u8,
                        mod_srcs: 0,
                        mod1_depth: 0,
                        mod2_depth: 0,
                    },
                    OscRegs {
                        oct: 0,
                        semi: 0,
                        fine: 2,
                        wave: WaveId::ElPno as u8,
                        mod_srcs: pack_srcs(ModSrc::Lfo1, ModSrc::Off),
                        mod1_depth: 2,
                        mod2_depth: 0,
                    },
                ],
                dcas: [
                    DcaRegs::new(true, 44, ModSrc::Env1, 46, ModSrc::Off, 0),
                    DcaRegs::new(true, 0, ModSrc::Env1, 58, ModSrc::Vel2, 20),
                    DcaRegs::new(true, 58, ModSrc::Vel, 18, ModSrc::Off, 0),
                ],
                filt: FilterPanRegs {
                    cutoff: 72,
                    reso: 5,
                    key_track: 44,
                    filt_srcs: pack_srcs(ModSrc::Env2, ModSrc::Vel2),
                    mod1_depth: 32,
                    mod2_depth: 26,
                    dca4_env4: 63,
                    pan: 8,
                    pan_mod_src: ModSrc::Lfo2 as u8,
                    pan_mod_amt: 22,
                    mode_bits: MODE_AM | MODE_ENV_RESET,
                    glide: 0,
                },
                lfos: [
                    LfoRegs::new(22, 4, 10, 24, LfoWave::Triangle, false, true, ModSrc::Off),
                    LfoRegs::new(14, 24, 32, 8, LfoWave::Triangle, false, false, ModSrc::Off),
                    idle_lfo,
                ],
                envs: [
                    EnvRegs::new(63, 12, 0, 0, 16, 28, 22, 34, 8, 8),
                    EnvRegs::new(60, 28, 12, 0, 26, 38, 26, 28, 6, 7),
                    idle_env,
                    EnvRegs::new(63, 44, 18, 0, 30, 44, 28, 26, 4, 6),
                ],
            },
            Self::TornFormantSync => Esq1Patch {
                oscs: [
                    OscRegs {
                        oct: 0,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Saw as u8,
                        mod_srcs: pack_srcs(ModSrc::Lfo1, ModSrc::Off),
                        mod1_depth: 3,
                        mod2_depth: 0,
                    },
                    OscRegs {
                        oct: 1,
                        semi: 5,
                        fine: 6,
                        wave: WaveId::Formt3 as u8,
                        mod_srcs: pack_srcs(ModSrc::Env1, ModSrc::Lfo2),
                        mod1_depth: 44,
                        mod2_depth: 16,
                    },
                    OscRegs {
                        oct: -1,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Pulse as u8,
                        mod_srcs: 0,
                        mod1_depth: 0,
                        mod2_depth: 0,
                    },
                ],
                dcas: [
                    DcaRegs::new(true, 46, ModSrc::Off, 0, ModSrc::Off, 0),
                    DcaRegs::new(true, 62, ModSrc::Off, 0, ModSrc::Off, 0),
                    DcaRegs::new(true, 36, ModSrc::Off, 0, ModSrc::Off, 0),
                ],
                filt: FilterPanRegs {
                    cutoff: 58,
                    reso: 17,
                    key_track: 38,
                    filt_srcs: pack_srcs(ModSrc::Env2, ModSrc::XCtrl),
                    mod1_depth: 36,
                    mod2_depth: 24,
                    dca4_env4: 63,
                    pan: 8,
                    pan_mod_src: ModSrc::Kybd as u8,
                    pan_mod_amt: 14,
                    mode_bits: MODE_SYNC | MODE_OSC_RESET,
                    glide: 10,
                },
                lfos: [
                    LfoRegs::new(25, 0, 14, 26, LfoWave::Triangle, false, true, ModSrc::Wheel),
                    LfoRegs::new(12, 16, 28, 12, LfoWave::Triangle, true, true, ModSrc::Off),
                    idle_lfo,
                ],
                envs: [
                    EnvRegs::new(63, -18, 8, 4, 28, 36, 22, 20, 6, 5),
                    EnvRegs::new(62, 36, 24, 2, 24, 36, 24, 24, 6, 6),
                    idle_env,
                    EnvRegs::new(63, 58, 52, 1, 20, 32, 24, 18, 4, 4),
                ],
            },
            Self::CurtisBrassPad => Esq1Patch {
                oscs: [
                    OscRegs {
                        oct: 0,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Saw as u8,
                        mod_srcs: pack_srcs(ModSrc::Env1, ModSrc::Lfo1),
                        mod1_depth: 2,
                        mod2_depth: 3,
                    },
                    OscRegs {
                        oct: 0,
                        semi: 0,
                        fine: 5,
                        wave: WaveId::Pulse2 as u8,
                        mod_srcs: pack_srcs(ModSrc::Env1, ModSrc::Lfo1),
                        mod1_depth: -2,
                        mod2_depth: 3,
                    },
                    OscRegs {
                        oct: -1,
                        semi: 0,
                        fine: 2,
                        wave: WaveId::Saw as u8,
                        mod_srcs: pack_srcs(ModSrc::Lfo1, ModSrc::Off),
                        mod1_depth: 2,
                        mod2_depth: 0,
                    },
                ],
                dcas: [
                    DcaRegs::new(true, 56, ModSrc::Off, 0, ModSrc::Off, 0),
                    DcaRegs::new(true, 56, ModSrc::Off, 0, ModSrc::Off, 0),
                    DcaRegs::new(true, 42, ModSrc::Off, 0, ModSrc::Off, 0),
                ],
                filt: FilterPanRegs {
                    cutoff: 40,
                    reso: 9,
                    key_track: 36,
                    filt_srcs: pack_srcs(ModSrc::Env2, ModSrc::Vel),
                    mod1_depth: 44,
                    mod2_depth: 20,
                    dca4_env4: 63,
                    pan: 8,
                    pan_mod_src: ModSrc::Lfo2 as u8,
                    pan_mod_amt: 16,
                    mode_bits: 0,
                    glide: 4,
                },
                lfos: [
                    LfoRegs::new(23, 2, 12, 28, LfoWave::Triangle, false, true, ModSrc::Off),
                    LfoRegs::new(8, 18, 24, 10, LfoWave::Triangle, false, true, ModSrc::Off),
                    idle_lfo,
                ],
                envs: [
                    EnvRegs::new(18, 0, 0, 3, 12, 16, 16, 20, 4, 4),
                    EnvRegs::new(58, 42, 34, 14, 28, 38, 30, 26, 6, 5),
                    idle_env,
                    EnvRegs::new(63, 56, 50, 10, 24, 36, 32, 18, 3, 4),
                ],
            },
            Self::GuidoChoir => Esq1Patch {
                oscs: [
                    OscRegs {
                        oct: 0,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Voice1 as u8,
                        mod_srcs: pack_srcs(ModSrc::Lfo1, ModSrc::Off),
                        mod1_depth: 3,
                        mod2_depth: 0,
                    },
                    OscRegs {
                        oct: 0,
                        semi: 0,
                        fine: 6,
                        wave: WaveId::EPno2 as u8,
                        mod_srcs: pack_srcs(ModSrc::Lfo2, ModSrc::Off),
                        mod1_depth: 3,
                        mod2_depth: 0,
                    },
                    OscRegs {
                        oct: 1,
                        semi: 0,
                        fine: 3,
                        wave: WaveId::Voice2 as u8,
                        mod_srcs: pack_srcs(ModSrc::Lfo1, ModSrc::Off),
                        mod1_depth: -2,
                        mod2_depth: 0,
                    },
                ],
                dcas: [
                    DcaRegs::new(true, 56, ModSrc::Off, 0, ModSrc::Off, 0),
                    DcaRegs::new(true, 52, ModSrc::Lfo3, 18, ModSrc::Off, 0),
                    DcaRegs::new(true, 34, ModSrc::Env3, 24, ModSrc::Off, 0),
                ],
                filt: FilterPanRegs {
                    cutoff: 64,
                    reso: 11,
                    key_track: 40,
                    filt_srcs: pack_srcs(ModSrc::Env2, ModSrc::Lfo3),
                    mod1_depth: 26,
                    mod2_depth: 14,
                    dca4_env4: 63,
                    pan: 8,
                    pan_mod_src: ModSrc::Lfo2 as u8,
                    pan_mod_amt: 26,
                    mode_bits: 0,
                    glide: 0,
                },
                lfos: [
                    LfoRegs::new(21, 6, 14, 24, LfoWave::Triangle, false, true, ModSrc::Off),
                    LfoRegs::new(15, 8, 16, 20, LfoWave::Triangle, false, true, ModSrc::Off),
                    LfoRegs::new(7, 20, 30, 14, LfoWave::Triangle, false, true, ModSrc::Off),
                ],
                envs: [
                    idle_env,
                    EnvRegs::new(50, 42, 36, 22, 32, 40, 34, 16, 2, 4),
                    EnvRegs::new(63, 30, 48, 26, 36, 42, 34, 16, 2, 4),
                    EnvRegs::new(60, 56, 52, 20, 30, 40, 36, 18, 2, 4),
                ],
            },
            Self::MiamiSimmonsTom => Esq1Patch {
                oscs: [
                    OscRegs {
                        oct: -1,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Kick as u8,
                        mod_srcs: pack_srcs(ModSrc::Env1, ModSrc::Off),
                        mod1_depth: 48,
                        mod2_depth: 0,
                    },
                    OscRegs {
                        oct: 0,
                        semi: 7,
                        fine: 0,
                        wave: WaveId::Noise3 as u8,
                        mod_srcs: pack_srcs(ModSrc::Env1, ModSrc::Off),
                        mod1_depth: 36,
                        mod2_depth: 0,
                    },
                    OscRegs {
                        oct: -1,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Sine as u8,
                        mod_srcs: pack_srcs(ModSrc::Env1, ModSrc::Off),
                        mod1_depth: 48,
                        mod2_depth: 0,
                    },
                ],
                dcas: [
                    DcaRegs::new(true, 58, ModSrc::Off, 0, ModSrc::Off, 0),
                    DcaRegs::new(true, 0, ModSrc::Env3, 50, ModSrc::Vel2, 18),
                    DcaRegs::new(true, 54, ModSrc::Off, 0, ModSrc::Off, 0),
                ],
                filt: FilterPanRegs {
                    cutoff: 48,
                    reso: 13,
                    key_track: 24,
                    filt_srcs: pack_srcs(ModSrc::Env2, ModSrc::Vel2),
                    mod1_depth: 46,
                    mod2_depth: 22,
                    dca4_env4: 63,
                    pan: 8,
                    pan_mod_src: ModSrc::Kybd as u8,
                    pan_mod_amt: 20,
                    mode_bits: MODE_SYNC | MODE_ENV_RESET | MODE_OSC_RESET | MODE_CYCLE,
                    glide: 0,
                },
                lfos: [idle_lfo, idle_lfo, idle_lfo],
                envs: [
                    EnvRegs::new(63, 14, 0, 0, 14, 22, 18, 28, 8, 4),
                    EnvRegs::new(63, 18, 0, 0, 18, 26, 20, 28, 8, 4),
                    EnvRegs::new(63, 0, 0, 0, 9, 14, 12, 32, 8, 4),
                    EnvRegs::new(63, 24, 0, 0, 22, 28, 22, 24, 6, 4),
                ],
            },
            Self::ByteBusXCtrlMatrix => Esq1Patch {
                oscs: [
                    OscRegs {
                        oct: 0,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Synth1 as u8,
                        mod_srcs: pack_srcs(ModSrc::XCtrl, ModSrc::Lfo1),
                        mod1_depth: 12,
                        mod2_depth: 3,
                    },
                    OscRegs {
                        oct: 0,
                        semi: 7,
                        fine: 4,
                        wave: WaveId::Formt4 as u8,
                        mod_srcs: pack_srcs(ModSrc::XCtrl, ModSrc::Env1),
                        mod1_depth: 38,
                        mod2_depth: 26,
                    },
                    OscRegs {
                        oct: -1,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::FourOcts as u8,
                        mod_srcs: 0,
                        mod1_depth: 0,
                        mod2_depth: 0,
                    },
                ],
                dcas: [
                    DcaRegs::new(true, 54, ModSrc::Off, 0, ModSrc::Off, 0),
                    DcaRegs::new(true, 48, ModSrc::XCtrl, 28, ModSrc::Off, 0),
                    DcaRegs::new(true, 44, ModSrc::Off, 0, ModSrc::Off, 0),
                ],
                filt: FilterPanRegs {
                    cutoff: 52,
                    reso: 18,
                    key_track: 36,
                    filt_srcs: pack_srcs(ModSrc::XCtrl, ModSrc::Env2),
                    mod1_depth: 44,
                    mod2_depth: 34,
                    dca4_env4: 63,
                    pan: 8,
                    pan_mod_src: ModSrc::XCtrl as u8,
                    pan_mod_amt: 36,
                    mode_bits: MODE_SYNC | MODE_ENV_RESET,
                    glide: 4,
                },
                lfos: [
                    LfoRegs::new(26, 8, 20, 12, LfoWave::Noise, false, true, ModSrc::XCtrl),
                    idle_lfo,
                    idle_lfo,
                ],
                envs: [
                    EnvRegs::new(56, 18, 0, 1, 20, 30, 20, 24, 6, 6),
                    EnvRegs::new(62, 30, 18, 1, 24, 34, 24, 24, 6, 6),
                    idle_env,
                    EnvRegs::new(63, 52, 42, 0, 22, 34, 24, 20, 4, 5),
                ],
            },
            Self::PrimeOctavePluck => Esq1Patch {
                oscs: [
                    OscRegs {
                        oct: 0,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Synth3 as u8,
                        mod_srcs: 0,
                        mod1_depth: 0,
                        mod2_depth: 0,
                    },
                    OscRegs {
                        oct: 0,
                        semi: 0,
                        fine: 4,
                        wave: WaveId::OctFifth as u8,
                        mod_srcs: pack_srcs(ModSrc::Env1, ModSrc::Off),
                        mod1_depth: 12,
                        mod2_depth: 0,
                    },
                    OscRegs {
                        oct: -1,
                        semi: 0,
                        fine: 0,
                        wave: WaveId::Pulse as u8,
                        mod_srcs: 0,
                        mod1_depth: 0,
                        mod2_depth: 0,
                    },
                ],
                dcas: [
                    DcaRegs::new(true, 58, ModSrc::Off, 0, ModSrc::Off, 0),
                    DcaRegs::new(true, 46, ModSrc::Env1, 24, ModSrc::Off, 0),
                    DcaRegs::new(true, 42, ModSrc::Off, 0, ModSrc::Off, 0),
                ],
                filt: FilterPanRegs {
                    cutoff: 44,
                    reso: 15,
                    key_track: 42,
                    filt_srcs: pack_srcs(ModSrc::Env2, ModSrc::Vel2),
                    mod1_depth: 52,
                    mod2_depth: 24,
                    dca4_env4: 63,
                    pan: 8,
                    pan_mod_src: ModSrc::Kybd as u8,
                    pan_mod_amt: 16,
                    mode_bits: MODE_ENV_RESET,
                    glide: 0,
                },
                lfos: [idle_lfo, idle_lfo, idle_lfo],
                envs: [
                    EnvRegs::new(48, 0, 0, 0, 12, 18, 14, 28, 8, 6),
                    EnvRegs::new(63, 14, 4, 0, 18, 28, 20, 30, 8, 8),
                    idle_env,
                    EnvRegs::new(63, 28, 8, 0, 22, 34, 22, 24, 6, 7),
                ],
            },
        }
    }
}

// ============================================================================
// 5. Bipolar Envelope, LFO, Clocked Oscillator & Authored Four-Pole Filter
// ============================================================================

#[inline]
fn rate_to_seconds(rate: u8) -> f32 {
    if rate == 0 {
        return 0.000_6_f32;
    }
    // Authored exponential time mapping, not a calibrated hardware rate table.
    0.001_2_f32 * fast_exp2((rate.min(63) as f32) * 0.215_f32)
}

#[derive(Clone, Copy, Debug, Default)]
struct EnvState {
    stage: u8, // 0=Idle, 1=R1->L1, 2=R2->L2, 3=R3->L3, 4=Sustain, 5=R4->0
    level: f32,
    vel_scale: f32,
}

impl EnvState {
    #[inline]
    fn trigger(&mut self, regs: &EnvRegs, vel: f32, reset_zero: bool) {
        if reset_zero {
            self.level = 0.0_f32;
        }
        let v_sens = (regs.lvl_vel.min(63) as f32) * (1.0_f32 / 63.0_f32);
        self.vel_scale = (1.0_f32 - v_sens) + v_sens * vel.clamp(0.0_f32, 1.25_f32);
        self.stage = 1;
    }

    #[inline]
    fn release(&mut self, cycle: bool) {
        if !cycle && self.stage != 0 && self.stage != 5 {
            self.stage = 5;
        }
    }

    #[inline]
    fn step(
        &mut self,
        regs: &EnvRegs,
        gate: bool,
        cycle: bool,
        vel: f32,
        key_norm: f32,
        decay_mul: f32,
        inv_sr: f32,
    ) -> f32 {
        if self.stage == 0 {
            self.level = 0.0_f32;
            return 0.0_f32;
        }
        if !gate && !cycle && self.stage >= 1 && self.stage <= 4 {
            self.stage = 5;
        }
        let target_scale = self.vel_scale;
        let vel_atk = ((regs.atk_vel_kbd >> 4) & 0x0F) as f32 * (1.0_f32 / 15.0_f32);
        let kbd_dk = (regs.atk_vel_kbd & 0x0F) as f32 * (1.0_f32 / 15.0_f32);
        let kbd_time_mul = fast_exp2(-kbd_dk * key_norm.clamp(-1.0_f32, 1.5_f32) * 1.5_f32);

        match self.stage {
            0 => 0.0_f32,
            1 => {
                let tgt = (regs.l1 as f32) * (1.0_f32 / 63.0_f32) * target_scale;
                let atk_shorten = 1.0_f32 / (1.0_f32 + 3.0_f32 * vel_atk * vel);
                let dur = (rate_to_seconds(regs.r1) * atk_shorten).max(0.000_5_f32);
                let step_amt = (inv_sr / dur) * 1.6_f32;
                let diff = tgt - self.level;
                if diff.abs() <= step_amt {
                    self.level = tgt;
                    self.stage = 2;
                } else {
                    self.level += diff.signum() * step_amt;
                }
                self.level
            }
            2 => {
                let tgt = (regs.l2 as f32) * (1.0_f32 / 63.0_f32) * target_scale;
                let dur = (rate_to_seconds(regs.r2) * kbd_time_mul * decay_mul).max(0.000_8_f32);
                let diff = tgt - self.level;
                let pole = (inv_sr / dur).min(0.45_f32);
                self.level =
                    flush_subnormal(self.level + pole * diff + diff.signum() * 0.15_f32 * pole);
                if (tgt - self.level).abs() < 0.008_f32 || (diff * (tgt - self.level)) <= 0.0_f32 {
                    self.level = tgt;
                    self.stage = 3;
                }
                self.level
            }
            3 => {
                let tgt = if cycle && !gate {
                    0.0_f32
                } else {
                    (regs.l3 as f32) * (1.0_f32 / 63.0_f32) * target_scale
                };
                let dur = (rate_to_seconds(regs.r3) * kbd_time_mul * decay_mul).max(0.000_8_f32);
                let diff = tgt - self.level;
                let pole = (inv_sr / dur).min(0.45_f32);
                self.level =
                    flush_subnormal(self.level + pole * diff + diff.signum() * 0.12_f32 * pole);
                if (tgt - self.level).abs() < 0.006_f32 || (diff * (tgt - self.level)) <= 0.0_f32 {
                    self.level = tgt;
                    self.stage = if cycle && !gate { 5 } else { 4 };
                }
                self.level
            }
            4 => {
                self.level = (regs.l3 as f32) * (1.0_f32 / 63.0_f32) * target_scale;
                if cycle && !gate {
                    self.stage = 5;
                }
                self.level
            }
            _ => {
                let dur = (rate_to_seconds(regs.r4) * decay_mul).max(0.000_8_f32);
                let pole = (inv_sr / dur).min(0.45_f32);
                let magnitude =
                    (self.level.abs() * (1.0_f32 - pole) - 0.04_f32 * pole).max(0.0_f32);
                self.level = flush_subnormal(self.level.signum() * magnitude);
                if self.level.abs() < 0.001_5_f32 {
                    self.level = 0.0_f32;
                    self.stage = 0;
                }
                self.level
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct LfoState {
    phase: f32,
    ramp: f32,
    noise_hold: f32,
    value: f32,
}

impl LfoState {
    #[inline]
    fn trigger(&mut self, regs: &LfoRegs) {
        if (regs.cfg & (1 << 5)) != 0 {
            self.phase = 0.0_f32;
            self.value = 0.0_f32;
        }
        self.ramp = 0.0_f32;
    }

    #[inline]
    fn step(&mut self, regs: &LfoRegs, mod_bus: &[f32; 16], rng: &mut u32, inv_sr: f32) -> f32 {
        let hz = 0.08_f32 * fast_exp2((regs.freq.min(63) as f32) * 0.135_f32);
        let jitter = if (regs.cfg & (1 << 4)) != 0 {
            1.0_f32 + 0.04_f32 * self.noise_hold
        } else {
            1.0_f32
        };
        let prev = self.phase;
        self.phase += hz * jitter * inv_sr;
        if self.phase >= 1.0_f32 {
            self.phase -= 1.0_f32;
            self.noise_hold = (next_lfsr(rng) as f32) * (1.0_f32 / 128.0_f32);
        } else if prev < 0.5_f32 && self.phase >= 0.5_f32 {
            self.noise_hold = (next_lfsr(rng) as f32) * (1.0_f32 / 128.0_f32);
        }

        if regs.delay == 0 {
            self.ramp = 1.0_f32;
        } else if self.ramp < 1.0_f32 {
            let delay_sec = 0.02_f32 * fast_exp2((regs.delay.min(63) as f32) * 0.11_f32);
            self.ramp = (self.ramp + inv_sr / delay_sec).min(1.0_f32);
        }

        let raw = match LfoWave::from_bits(regs.cfg >> 6) {
            LfoWave::Triangle => {
                let p = self.phase;
                if p < 0.25_f32 {
                    p * 4.0_f32
                } else if p < 0.75_f32 {
                    2.0_f32 - p * 4.0_f32
                } else {
                    p * 4.0_f32 - 4.0_f32
                }
            }
            LfoWave::Sawtooth => 1.0_f32 - 2.0_f32 * self.phase,
            LfoWave::Square => {
                if self.phase < 0.5_f32 {
                    1.0_f32
                } else {
                    -1.0_f32
                }
            }
            LfoWave::Noise => self.noise_hold,
        };

        let l1 = (regs.l1.min(63) as f32) * (1.0_f32 / 63.0_f32);
        let l2 = (regs.l2.min(63) as f32) * (1.0_f32 / 63.0_f32);
        let base_depth = l1 + (l2 - l1) * self.ramp;
        let mod_idx = (regs.cfg & 0x0F) as usize;
        let mod_add = if mod_idx != 0 {
            mod_bus[mod_idx].clamp(0.0_f32, 1.0_f32) * (1.0_f32 - base_depth)
        } else {
            0.0_f32
        };
        self.value = raw * (base_depth + mod_add).clamp(0.0_f32, 1.0_f32);
        self.value
    }
}

/// Authored nonlinear four-pole TPT low-pass approximation. Its feedback and
/// compensation are not a circuit model or measured CEM3379 transfer function.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cem3379Filter {
    s: [f32; 4],
}

impl Cem3379Filter {
    pub fn reset(&mut self) {
        self.s = [0.0_f32; 4];
    }

    #[inline]
    pub fn step(&mut self, input: f32, cutoff_hz: f32, reso_norm: f32, sample_rate: f32) -> f32 {
        let sample_rate = host_rate(sample_rate);
        let input = finite_or(input, 0.0_f32).clamp(-16.0_f32, 16.0_f32);
        if self.s.iter().any(|state| !state.is_finite()) {
            self.reset();
        }
        let fc = finite_or(cutoff_hz, 20.0_f32).clamp(20.0_f32, 0.44_f32 * sample_rate);
        // Fast tan(pi * fc / sr) rational approximation
        let w = PI * fc / sample_rate;
        let w2 = w * w;
        let g = (w * (1.0_f32 + w2 * (0.333_333_34_f32 + 0.133_333_34_f32 * w2))).min(3.2_f32);
        let g1 = g / (1.0_f32 + g);
        let g2 = g1 * g1;
        let g3 = g2 * g1;
        let g4 = g2 * g2;

        // Authored feedback reaches the self-oscillating region near the top.
        let k = 4.15_f32 * finite_or(reso_norm, 0.0_f32).clamp(0.0_f32, 1.0_f32);
        let s_sum = g3 * self.s[0] + g2 * self.s[1] + g1 * self.s[2] + self.s[3];
        let s_norm = (1.0_f32 / (1.0_f32 + g)) * s_sum;

        // Authored resonance gain compensation.
        let comp_in = input * (1.0_f32 + 0.38_f32 * k);
        let u = fast_tanh((comp_in - k * s_norm) / (1.0_f32 + k * g4));

        let mut x = u;
        let mut idx = 0usize;
        while idx < 4 {
            let v = g1 * (x - self.s[idx]);
            let y = v + self.s[idx];
            self.s[idx] = flush_subnormal(y + v);
            x = fast_tanh(y);
            idx += 1;
        }
        x
    }
}

/// Single authored three-oscillator hybrid voice with envelope, filter and pan stages.
#[derive(Clone, Copy, Debug)]
pub struct Esq1Voice {
    doc_acc: [u32; 3],
    doc_zoh: [i8; 3],
    doc_clock: f32,
    envs: [EnvState; 4],
    lfos: [LfoState; 3],
    vcf: Cem3379Filter,
    cur_pitch_semi: f32,
    target_pitch_semi: f32,
    vel: f32,
    gate: bool,
    rng: u32,
    seed: u32,
    card_trim: f32,
}

impl Default for Esq1Voice {
    fn default() -> Self {
        Self::with_card_trim(0.0_f32, 0xE501_1986)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct VoiceAuxMod {
    pub cutoff_offset_semi: f32,
    pub reso_override: Option<f32>,
    pub wave1_override: Option<u8>,
    pub osc2_semi_offset: f32,
    pub xmod_override: Option<u8>,
    pub env_mod_scale: f32,
    pub decay_time_mul: f32,
    pub lfo_pan_boost: f32,
    pub ext_audio_in: f32,
    pub wheel: f32,
    pub pedal: f32,
    pub xctrl_bipolar: f32,
    pub press: f32,
}

impl Default for VoiceAuxMod {
    fn default() -> Self {
        Self::neutral()
    }
}

impl VoiceAuxMod {
    #[inline]
    pub const fn neutral() -> Self {
        Self {
            cutoff_offset_semi: 0.0_f32,
            reso_override: None,
            wave1_override: None,
            osc2_semi_offset: 0.0_f32,
            xmod_override: None,
            env_mod_scale: 1.0_f32,
            decay_time_mul: 1.0_f32,
            lfo_pan_boost: 0.0_f32,
            ext_audio_in: 0.0_f32,
            wheel: 0.0_f32,
            pedal: 0.0_f32,
            xctrl_bipolar: 0.0_f32,
            press: 0.0_f32,
        }
    }

    #[inline]
    fn sanitized(mut self) -> Self {
        self.cutoff_offset_semi =
            finite_or(self.cutoff_offset_semi, 0.0_f32).clamp(-120.0_f32, 120.0_f32);
        self.reso_override = self
            .reso_override
            .filter(|value| value.is_finite())
            .map(|value| value.clamp(0.0_f32, 1.0_f32));
        self.wave1_override = self.wave1_override.map(|value| value & 31);
        self.osc2_semi_offset =
            finite_or(self.osc2_semi_offset, 0.0_f32).clamp(-96.0_f32, 96.0_f32);
        self.xmod_override = self.xmod_override.map(|value| value & 0x3f);
        self.env_mod_scale = finite_or(self.env_mod_scale, 1.0_f32).clamp(0.0_f32, 2.5_f32);
        self.decay_time_mul = finite_or(self.decay_time_mul, 1.0_f32).clamp(0.25_f32, 4.0_f32);
        self.lfo_pan_boost = finite_or(self.lfo_pan_boost, 0.0_f32).clamp(0.0_f32, 1.0_f32);
        self.ext_audio_in = finite_or(self.ext_audio_in, 0.0_f32).clamp(-16.0_f32, 16.0_f32);
        self.wheel = finite_or(self.wheel, 0.0_f32).clamp(0.0_f32, 1.0_f32);
        self.pedal = finite_or(self.pedal, 0.0_f32).clamp(0.0_f32, 1.0_f32);
        self.xctrl_bipolar = finite_or(self.xctrl_bipolar, 0.0_f32).clamp(-1.0_f32, 1.0_f32);
        self.press = finite_or(self.press, 0.0_f32).clamp(0.0_f32, 1.0_f32);
        self
    }
}

impl Esq1Voice {
    pub const fn with_card_trim(card_trim: f32, seed: u32) -> Self {
        Self {
            doc_acc: [0; 3],
            doc_zoh: [0; 3],
            doc_clock: 1.0_f32,
            envs: [EnvState {
                stage: 0,
                level: 0.0_f32,
                vel_scale: 1.0_f32,
            }; 4],
            lfos: [LfoState {
                phase: 0.0_f32,
                ramp: 0.0_f32,
                noise_hold: 0.0_f32,
                value: 0.0_f32,
            }; 3],
            vcf: Cem3379Filter { s: [0.0_f32; 4] },
            cur_pitch_semi: 60.0_f32,
            target_pitch_semi: 60.0_f32,
            vel: 0.8_f32,
            gate: false,
            rng: seed,
            seed,
            card_trim: if card_trim > 0.05_f32 {
                0.05_f32
            } else if card_trim < -0.05_f32 {
                -0.05_f32
            } else if card_trim != card_trim {
                0.0_f32
            } else {
                card_trim
            },
        }
    }

    pub fn reset(&mut self) {
        let trim = self.card_trim;
        let seed = self.seed;
        *self = Self::with_card_trim(trim, seed);
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.gate || self.envs.iter().any(|envelope| envelope.stage != 0)
    }

    #[inline]
    pub fn env2_value(&self) -> f32 {
        self.envs[1].level
    }

    #[inline]
    pub fn note_on(&mut self, midi_note: f32, vel: f32, patch: &Esq1Patch) {
        if !midi_note.is_finite() || !vel.is_finite() || vel <= 0.0_f32 {
            self.note_off(patch);
            return;
        }
        let was_active = self.is_active();
        self.target_pitch_semi = midi_note.clamp(0.0_f32, 127.0_f32);
        if patch.filt.glide == 0 || !was_active {
            self.cur_pitch_semi = self.target_pitch_semi;
        }
        self.vel = vel.min(1.0_f32);
        self.gate = true;

        let env_reset = (patch.filt.mode_bits & MODE_ENV_RESET) != 0;
        let osc_reset = (patch.filt.mode_bits & MODE_OSC_RESET) != 0;
        if osc_reset {
            self.doc_acc = [0; 3];
            self.doc_zoh = [0; 3];
        }
        let mut e = 0usize;
        while e < 4 {
            self.envs[e].trigger(&patch.envs[e], self.vel, env_reset);
            e += 1;
        }
        let mut l = 0usize;
        while l < 3 {
            self.lfos[l].trigger(&patch.lfos[l]);
            l += 1;
        }
    }

    #[inline]
    pub fn set_pitch(&mut self, midi_note: f32, glide: u8) {
        if !midi_note.is_finite() {
            return;
        }
        self.target_pitch_semi = midi_note.clamp(0.0_f32, 127.0_f32);
        if glide == 0 {
            self.cur_pitch_semi = self.target_pitch_semi;
        }
    }

    #[inline]
    pub fn note_off(&mut self, patch: &Esq1Patch) {
        self.gate = false;
        let cycle = (patch.filt.mode_bits & MODE_CYCLE) != 0;
        let mut e = 0usize;
        while e < 4 {
            self.envs[e].release(cycle);
            e += 1;
        }
    }

    #[inline]
    pub fn step_voice(
        &mut self,
        patch: &Esq1Patch,
        aux: &VoiceAuxMod,
        sample_rate: f32,
    ) -> ([f32; 2], f32) {
        let sr = host_rate(sample_rate);
        let inv_sr = 1.0_f32 / sr;
        let aux = aux.sanitized();

        // Portamento
        if (self.target_pitch_semi - self.cur_pitch_semi).abs() > 1.0e-4_f32 {
            let glide_sec = 0.002_f32 * fast_exp2((patch.filt.glide.min(63) as f32) * 0.12_f32);
            let pole = (inv_sr / glide_sec).min(0.5_f32);
            self.cur_pitch_semi += pole * (self.target_pitch_semi - self.cur_pitch_semi);
        } else {
            self.cur_pitch_semi = self.target_pitch_semi;
        }

        let key_bipolar = (self.cur_pitch_semi - 60.0_f32) * (1.0_f32 / 36.0_f32);
        let key_unipolar =
            ((self.cur_pitch_semi - 36.0_f32) * (1.0_f32 / 60.0_f32)).clamp(0.0_f32, 1.2_f32);
        let cycle = (patch.filt.mode_bits & MODE_CYCLE) != 0;

        let mut mod_bus = [0.0_f32; 16];
        mod_bus[ModSrc::Vel as usize] = self.vel.clamp(0.0_f32, 1.0_f32);
        mod_bus[ModSrc::Vel2 as usize] =
            mod_bus[ModSrc::Vel as usize] * mod_bus[ModSrc::Vel as usize];
        mod_bus[ModSrc::Kybd as usize] = key_bipolar.clamp(-1.5_f32, 1.5_f32);
        mod_bus[ModSrc::Kybd2 as usize] = key_unipolar;
        mod_bus[ModSrc::Wheel as usize] = aux.wheel.clamp(0.0_f32, 1.0_f32);
        mod_bus[ModSrc::Pedal as usize] = aux.pedal.clamp(0.0_f32, 1.0_f32);
        mod_bus[ModSrc::XCtrl as usize] = aux.xctrl_bipolar.clamp(-1.0_f32, 1.0_f32);
        mod_bus[ModSrc::Press as usize] = aux.press.clamp(0.0_f32, 1.0_f32);
        for (index, lfo) in self.lfos.iter().enumerate() {
            mod_bus[1 + index] = lfo.value;
        }

        let mut e = 0usize;
        while e < 4 {
            let dm = if e == 1 || e == 3 {
                aux.decay_time_mul
            } else {
                1.0_f32
            };
            mod_bus[4 + e] = self.envs[e].step(
                &patch.envs[e],
                self.gate,
                cycle && e == 3,
                self.vel,
                key_bipolar,
                dm,
                inv_sr,
            );
            e += 1;
        }
        // All LFOs see the previous LFO tick, rather than an order-dependent
        // mix of new values and zeroes. Envelope/performance sources are current.
        let lfo_bus = mod_bus;
        let mut l = 0usize;
        while l < 3 {
            let mut v = self.lfos[l].step(&patch.lfos[l], &lfo_bus, &mut self.rng, inv_sr);
            if l == 0 && aux.lfo_pan_boost > 0.001_f32 {
                let raw_boost = v
                    + (if self.lfos[0].phase < 0.5_f32 {
                        1.0_f32
                    } else {
                        -1.0_f32
                    }) * 0.25_f32
                        * aux.lfo_pan_boost;
                v = raw_boost.clamp(-1.0_f32, 1.0_f32);
            }
            self.lfos[l].value = v;
            mod_bus[1 + l] = v;
            l += 1;
        }

        // Keep free-running LFO time when called while idle, but never open the
        // VCA or start untriggered oscillators merely because Ext Audio is wired.
        if !self.is_active() {
            self.vcf.reset();
            return ([0.0_f32, 0.0_f32], 0.0_f32);
        }

        let doc_mix = self.oscillator_mix(patch, &aux, &mod_bus, inv_sr);

        // Authored four-pole nonlinear filter approximation.
        let (fm1, fm2) = unpack_srcs(patch.filt.filt_srcs);
        let mut fm1_amt = (patch.filt.mod1_depth as f32) * (1.0_f32 / 63.0_f32);
        if fm1 == ModSrc::Env2 {
            fm1_amt *= aux.env_mod_scale;
        }
        let fm2_amt = (patch.filt.mod2_depth as f32) * (1.0_f32 / 63.0_f32);
        let ktrk = (patch.filt.key_track as f32) * (1.0_f32 / 63.0_f32);

        let cutoff_semi = 21.0_f32
            + (patch.filt.cutoff as f32) * 0.88_f32
            + aux.cutoff_offset_semi
            + (self.cur_pitch_semi - 60.0_f32) * ktrk
            + (mod_bus[fm1 as usize] * fm1_amt + mod_bus[fm2 as usize] * fm2_amt) * 64.0_f32;
        let cutoff_hz =
            midi_note_to_hz(cutoff_semi.clamp(16.0_f32, 134.0_f32)) * (1.0_f32 + self.card_trim);
        let reso_norm = aux
            .reso_override
            .unwrap_or((patch.filt.reso as f32) * (1.0_f32 / 31.0_f32));

        let vcf_out = self.vcf.step(
            doc_mix + aux.ext_audio_in * 0.5_f32,
            cutoff_hz,
            reso_norm,
            sr,
        );

        // DCA4 (hardwired to ENV4) followed by the authored stereo pan law.
        let env4_gain = if self.envs[3].stage != 0 {
            let depth = (patch.filt.dca4_env4 as f32) * (1.0_f32 / 63.0_f32);
            (mod_bus[ModSrc::Env4 as usize].max(0.0_f32) * depth).clamp(0.0_f32, 1.0_f32)
        } else {
            0.0_f32
        };
        let post_dca4 = vcf_out * env4_gain;

        let pan_src = ModSrc::from_nibble(patch.filt.pan_mod_src);
        let pan_setting = patch.filt.pan.min(15) as f32;
        let pan_base = (pan_setting - 8.0_f32)
            / if pan_setting <= 8.0_f32 {
                8.0_f32
            } else {
                7.0_f32
            };
        let pan_mod =
            mod_bus[pan_src as usize] * ((patch.filt.pan_mod_amt as f32) * (1.0_f32 / 63.0_f32));
        let pan =
            (pan_base + pan_mod + mod_bus[ModSrc::Lfo2 as usize] * aux.lfo_pan_boost * 0.45_f32)
                .clamp(-1.0_f32, 1.0_f32);

        let [gain_l, gain_r] = pan_gains(pan);

        ([post_dca4 * gain_l, post_dca4 * gain_r], doc_mix)
    }

    /// Shared by the complete voice and the free-running Patch Studio bank.
    #[inline]
    fn oscillator_mix(&mut self, patch: &Esq1Patch, aux: &VoiceAuxMod, mod_bus: &[f32; 16], inv_sr: f32) -> f32 {
        let mode_bits = aux.xmod_override.unwrap_or(patch.filt.mode_bits);
        let sync_on = (mode_bits & MODE_SYNC) != 0;
        let am_on = (mode_bits & MODE_AM) != 0;

        // Advance every authored chip tick. With host_rate >= 8 kHz this loop
        // performs at most four updates, including the initial priming tick.
        self.doc_clock += DOC_SAMPLE_RATE_HZ * inv_sr;
        while self.doc_clock >= 1.0_f32 {
            self.doc_clock -= 1.0_f32;

            let mut osc1_wrapped = false;
            let mut o = 0usize;
            while o < 3 {
                let regs = &patch.oscs[o];
                let (m1, m2) = unpack_srcs(regs.mod_srcs);
                let mut m1_amt = (regs.mod1_depth as f32) * (1.0_f32 / 63.0_f32);
                if o == 1 && m1 == ModSrc::Env1 {
                    m1_amt *= aux.env_mod_scale;
                }
                let m2_amt = (regs.mod2_depth as f32) * (1.0_f32 / 63.0_f32);
                let pitch_mod_semi =
                    (mod_bus[m1 as usize] * m1_amt + mod_bus[m2 as usize] * m2_amt) * 36.0_f32;
                let extra_o2 = if o == 1 {
                    aux.osc2_semi_offset
                } else {
                    0.0_f32
                };

                let semi_total = self.cur_pitch_semi
                    + (regs.oct as f32) * 12.0_f32
                    + (regs.semi as f32)
                    + (regs.fine as f32) * 0.04_f32
                    + pitch_mod_semi
                    + extra_o2;
                let hz = midi_note_to_hz(semi_total).clamp(4.0_f32, 13_000.0_f32);
                // 24-bit phase accumulator used by this model.
                let fc_inc =
                    ((hz * (16_777_216.0_f32 / DOC_SAMPLE_RATE_HZ)) as u32).min(0x007F_FFFF);
                let prev_acc = self.doc_acc[o];
                let next_acc = (prev_acc.wrapping_add(fc_inc)) & 0x00FF_FFFF;
                if o == 0 && next_acc < prev_acc {
                    osc1_wrapped = true;
                }
                if o == 1 && sync_on && osc1_wrapped {
                    self.doc_acc[1] = 0;
                } else {
                    self.doc_acc[o] = next_acc;
                }

                let wave_slot = if o == 0 {
                    aux.wave1_override.unwrap_or(regs.wave) & 31
                } else {
                    regs.wave & 31
                };
                if wave_slot == (WaveId::Noise2 as u8) {
                    if (self.doc_acc[o] >> 16) != (prev_acc >> 16) {
                        self.doc_zoh[o] = next_lfsr(&mut self.rng);
                    }
                } else {
                    let tbl_idx = ((self.doc_acc[o] >> 16) & 0xFF) as usize;
                    self.doc_zoh[o] = ESQ1_WAVE_ROM[wave_slot as usize][tbl_idx];
                }
                o += 1;
            }
        }

        // DCA 1..3 + AM stage (in AM mode, OSC1 amplitude-modulates OSC2, muting direct DCA1)
        let mut dca_gains = [0.0_f32; 3];
        let mut d = 0usize;
        while d < 3 {
            let dr = patch.dcas[d];
            if dr.enabled() {
                let (m1, m2) = unpack_srcs(dr.mod_srcs);
                let base = (dr.level() as f32) * (1.0_f32 / 63.0_f32);
                let m = mod_bus[m1 as usize] * ((dr.mod1_depth as f32) * (1.0_f32 / 63.0_f32))
                    + mod_bus[m2 as usize] * ((dr.mod2_depth as f32) * (1.0_f32 / 63.0_f32));
                dca_gains[d] = (base + m).clamp(0.0_f32, 1.0_f32);
            }
            d += 1;
        }

        let o0 = (self.doc_zoh[0] as f32) * (1.0_f32 / 128.0_f32);
        let o1 = (self.doc_zoh[1] as f32) * (1.0_f32 / 128.0_f32);
        let o2 = (self.doc_zoh[2] as f32) * (1.0_f32 / 128.0_f32);

        let doc_mix = if am_on {
            (o0 * o1 * 1.45_f32) * dca_gains[1] + o2 * dca_gains[2]
        } else {
            o0 * dca_gains[0] + o1 * dca_gains[1] + o2 * dca_gains[2]
        } * 0.42_f32;

        doc_mix
    }
}

// ============================================================================
// 6. Compact Tracker Wrapper (`Esq1LaneVoice`)
// ============================================================================

/// Compact single-lane ESQ-1 voice wrapper driven by `SOUND_PARAMS = 8` tracker locks.
#[derive(Clone, Copy, Debug, Default)]
pub struct Esq1LaneVoice {
    voice: Esq1Voice,
    prev_gate: bool,
}

const _: () = assert!(core::mem::size_of::<Esq1LaneVoice>() <= 256);

impl Esq1LaneVoice {
    pub fn reset(&mut self) {
        self.voice.reset();
        self.prev_gate = false;
    }

    #[inline]
    pub fn active(&self) -> bool {
        self.voice.is_active()
    }

    #[inline]
    pub fn step_lane(
        &mut self,
        patch: &Esq1Patch,
        macro_depth: f32,
        midi_note: f32,
        gate: bool,
        velocity: f32,
        bus_word: Option<u8>,
        params: &[f32; ESQ1_TRACKER_PARAMS],
        sample_rate: f32,
    ) -> [f32; 2] {
        self.step_lane_triggered(
            patch,
            macro_depth,
            midi_note,
            gate,
            false,
            velocity,
            bus_word,
            params,
            sample_rate,
        )
    }

    /// A high-gate trigger restarts the note; held gates without a trigger tie.
    #[inline]
    pub fn step_lane_triggered(
        &mut self,
        patch: &Esq1Patch,
        macro_depth: f32,
        midi_note: f32,
        gate: bool,
        trigger: bool,
        velocity: f32,
        bus_word: Option<u8>,
        params: &[f32; ESQ1_TRACKER_PARAMS],
        sample_rate: f32,
    ) -> [f32; 2] {
        self.step_lane_triggered_with_performance(
            patch,
            macro_depth,
            midi_note,
            gate,
            trigger,
            velocity,
            bus_word,
            params,
            sample_rate,
            [0.0; 3],
        )
    }

    /// Wheel, Pedal and Pressure are explicit saved/performance control values,
    /// not an implicit MIDI connection. Nonfinite values become neutral zero.
    #[inline]
    pub fn step_lane_triggered_with_performance(
        &mut self,
        patch: &Esq1Patch,
        macro_depth: f32,
        midi_note: f32,
        gate: bool,
        trigger: bool,
        velocity: f32,
        bus_word: Option<u8>,
        params: &[f32; ESQ1_TRACKER_PARAMS],
        sample_rate: f32,
        performance: [f32; 3],
    ) -> [f32; 2] {
        let d = finite_or(macro_depth, 0.0_f32).clamp(0.0_f32, 1.0_f32);
        let params: [f32; ESQ1_TRACKER_PARAMS] = core::array::from_fn(|i| {
            finite_or(params[i], DEFAULT_MACROS[i]).clamp(0.0_f32, 1.0_f32)
        });
        if gate && (!self.prev_gate || trigger) {
            self.voice.note_on(midi_note, velocity, patch);
        } else if !gate && self.prev_gate {
            self.voice.note_off(patch);
        } else if gate {
            self.voice.set_pitch(midi_note, patch.filt.glide);
        }
        self.prev_gate = gate;

        let wave1_override = if params[2] > 0.02_f32 && d > 0.05_f32 {
            Some(((params[2].clamp(0.0_f32, 0.999_9_f32) * 32.0_f32) as u8) & 31)
        } else {
            None
        };

        let xmod_override = if (params[4] - 0.25_f32).abs() > 0.08_f32 && d > 0.05_f32 {
            let base_flags = patch.filt.mode_bits & !(MODE_SYNC | MODE_AM);
            if params[4] < 0.34_f32 {
                Some(base_flags)
            } else if params[4] < 0.67_f32 {
                Some(base_flags | MODE_SYNC)
            } else {
                Some(base_flags | MODE_AM)
            }
        } else {
            None
        };

        let xctrl = bus_word.map_or(0.0_f32, |b| {
            (f32::from(b) * (1.0_f32 / 127.5_f32)) - 1.0_f32
        });
        let aux = VoiceAuxMod {
            cutoff_offset_semi: (params[0] - 0.5_f32) * 96.0_f32 * d,
            reso_override: Some(
                ((patch.filt.reso as f32) * (1.0_f32 / 31.0_f32) + (params[1] - 0.20_f32) * d)
                    .clamp(0.0_f32, 1.0_f32),
            ),
            wave1_override,
            osc2_semi_offset: (params[3] - 0.5_f32) * 48.0_f32 * d,
            xmod_override,
            env_mod_scale: (1.0_f32 + (params[5] - 0.5_f32) * 2.0_f32 * d).clamp(0.0_f32, 2.5_f32),
            decay_time_mul: fast_exp2((params[6] - 0.5_f32) * 4.0_f32 * d),
            lfo_pan_boost: ((params[7] - 0.5_f32) * 2.0_f32 * d).max(0.0_f32),
            ext_audio_in: 0.0_f32,
            wheel: performance[0],
            pedal: performance[1],
            xctrl_bipolar: xctrl,
            press: performance[2],
        };

        self.voice.step_voice(patch, &aux, sample_rate).0
    }
}

// ============================================================================
// 7. Patchbay 8-Voice Rotating Polyphonic Engine (`Esq1PolySynth`)
// ============================================================================

#[derive(Clone, Copy, Debug, Default)]
pub struct Esq1FrameOut {
    pub stereo: [f32; 2],
    pub raw_doc: [f32; 2],
    pub env2_cv: f32,
}

/// Full 8-voice round-robin ESQ-1 polyphonic engine for `PatchModule::Esq1Voice`.
#[derive(Clone, Copy, Debug)]
pub struct Esq1PolySynth {
    voices: [Esq1Voice; ESQ1_POLY_VOICES],
    next_voice: u8,
    active_voice: u8,
    prev_gate_hi: bool,
}

impl Default for Esq1PolySynth {
    fn default() -> Self {
        const TRIMS: [f32; ESQ1_POLY_VOICES] = [
            -0.015_f32, 0.011_f32, -0.008_f32, 0.014_f32, -0.012_f32, 0.007_f32, -0.005_f32,
            0.010_f32,
        ];
        let mut voices = [Esq1Voice::with_card_trim(0.0_f32, 1); ESQ1_POLY_VOICES];
        let mut i = 0usize;
        while i < ESQ1_POLY_VOICES {
            voices[i] = Esq1Voice::with_card_trim(
                TRIMS[i],
                0xE550_3000u32.wrapping_add((i as u32).wrapping_mul(0x9E37_79B9)),
            );
            i += 1;
        }
        Self {
            voices,
            next_voice: 0,
            active_voice: 0,
            prev_gate_hi: false,
        }
    }
}

impl Esq1PolySynth {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Triggers a specific voice via round-robin card rotation (`1 -> 8`).
    pub fn trigger_note(&mut self, midi_note: f32, velocity: f32, patch: &Esq1Patch) -> usize {
        if !midi_note.is_finite() || !velocity.is_finite() || velocity <= 0.0_f32 {
            return self.active_voice as usize;
        }
        let slot = if (patch.filt.mode_bits & MODE_MONO) != 0 {
            for voice in &mut self.voices[1..] {
                voice.note_off(patch);
            }
            0
        } else {
            let s = (self.next_voice as usize) & (ESQ1_POLY_VOICES - 1);
            self.next_voice = ((s + 1) & (ESQ1_POLY_VOICES - 1)) as u8;
            s
        };
        self.voices[slot].note_on(midi_note, velocity, patch);
        self.active_voice = slot as u8;
        slot
    }

    #[inline]
    pub fn active(&self) -> bool {
        self.voices.iter().any(Esq1Voice::is_active)
    }

    #[inline]
    pub fn step_patchbay(
        &mut self,
        patch: &Esq1Patch,
        ext_audio: Option<[f32; 2]>,
        gate_v: Option<f32>,
        voct_v: Option<f32>,
        cutoff_cv: Option<f32>,
        sync_wave_cv: Option<f32>,
        bus_word: Option<u8>,
        wave_scan_mode: bool,
        sample_rate: f32,
    ) -> Esq1FrameOut {
        self.step_patchbay_event(
            patch,
            ext_audio,
            gate_v,
            voct_v,
            cutoff_cv,
            sync_wave_cv,
            bus_word,
            wave_scan_mode,
            sample_rate,
            false,
        )
    }

    #[inline]
    pub fn step_patchbay_event(
        &mut self,
        patch: &Esq1Patch,
        ext_audio: Option<[f32; 2]>,
        gate_v: Option<f32>,
        voct_v: Option<f32>,
        cutoff_cv: Option<f32>,
        sync_wave_cv: Option<f32>,
        bus_word: Option<u8>,
        wave_scan_mode: bool,
        sample_rate: f32,
        retrigger: bool,
    ) -> Esq1FrameOut {
        self.step_patchbay_event_with_performance(
            patch,
            ext_audio,
            gate_v,
            voct_v,
            cutoff_cv,
            sync_wave_cv,
            bus_word,
            wave_scan_mode,
            sample_rate,
            retrigger,
            [0.0; 3],
        )
    }

    /// Explicit Wheel/Pedal/Pressure performance values, each normalized 0..1.
    #[inline]
    pub fn step_patchbay_event_with_performance(
        &mut self,
        patch: &Esq1Patch,
        ext_audio: Option<[f32; 2]>,
        gate_v: Option<f32>,
        voct_v: Option<f32>,
        cutoff_cv: Option<f32>,
        sync_wave_cv: Option<f32>,
        bus_word: Option<u8>,
        wave_scan_mode: bool,
        sample_rate: f32,
        retrigger: bool,
        performance: [f32; 3],
    ) -> Esq1FrameOut {
        let g_v = finite_or(gate_v.unwrap_or(0.0_f32), 0.0_f32);
        let gate_hi = if self.prev_gate_hi {
            g_v > 1.2_f32
        } else {
            g_v > 2.5_f32
        };
        let midi_note = 60.0_f32
            + finite_or(voct_v.unwrap_or(0.0_f32), 0.0_f32).clamp(-5.0_f32, 5.0_f32) * 12.0_f32;

        if gate_hi && (!self.prev_gate_hi || retrigger) {
            if self.prev_gate_hi {
                self.voices[self.active_voice as usize].note_off(patch);
            }
            let vel = (g_v * 0.1_f32).clamp(0.0_f32, 1.0_f32);
            self.trigger_note(midi_note, vel, patch);
        } else if !gate_hi && self.prev_gate_hi {
            let cur = (self.active_voice as usize) & (ESQ1_POLY_VOICES - 1);
            self.voices[cur].note_off(patch);
        } else if gate_hi {
            let cur = (self.active_voice as usize) & (ESQ1_POLY_VOICES - 1);
            self.voices[cur].set_pitch(midi_note, patch.filt.glide);
        }
        self.prev_gate_hi = gate_hi;

        // The hardware-inspired voice/filter path is mono before its pan stage.
        let ext_mono = ext_audio.map_or(0.0_f32, |p| {
            0.5_f32
                * (finite_or(p[0], 0.0_f32).clamp(-16.0_f32, 16.0_f32)
                    + finite_or(p[1], 0.0_f32).clamp(-16.0_f32, 16.0_f32))
        });
        let xctrl = bus_word.map_or(0.0_f32, |b| {
            (f32::from(b) * (1.0_f32 / 127.5_f32)) - 1.0_f32
        });

        let (wave1_override, osc2_semi_offset) =
            if let Some(sw) = sync_wave_cv.filter(|value| value.is_finite()) {
                if wave_scan_mode {
                    let slot = (((sw.clamp(0.0_f32, 9.99_f32) * 0.1_f32) * 32.0_f32) as u8) & 31;
                    (Some(slot), 0.0_f32)
                } else {
                    (None, sw.clamp(-5.0_f32, 5.0_f32) * 7.0_f32)
                }
            } else {
                (None, 0.0_f32)
            };

        let mut sum_l = 0.0_f32;
        let mut sum_r = 0.0_f32;
        let mut raw_doc_sum = 0.0_f32;
        let cur_idx = (self.active_voice as usize) & (ESQ1_POLY_VOICES - 1);

        let mut i = 0usize;
        while i < ESQ1_POLY_VOICES {
            let aux = VoiceAuxMod {
                cutoff_offset_semi: finite_or(cutoff_cv.unwrap_or(0.0_f32), 0.0_f32)
                    .clamp(-5.0_f32, 5.0_f32)
                    * 12.0_f32,
                reso_override: None,
                wave1_override,
                osc2_semi_offset,
                xmod_override: None,
                env_mod_scale: 1.0_f32,
                decay_time_mul: 1.0_f32,
                lfo_pan_boost: 0.0_f32,
                ext_audio_in: if i == cur_idx { ext_mono } else { 0.0_f32 },
                wheel: performance[0],
                pedal: performance[1],
                xctrl_bipolar: xctrl,
                press: performance[2],
            };
            let ([vl, vr], doc) = self.voices[i].step_voice(patch, &aux, sample_rate);
            sum_l += vl;
            sum_r += vr;
            raw_doc_sum += doc;
            i += 1;
        }

        let stereo_l = fast_tanh(sum_l * 0.85_f32);
        let stereo_r = fast_tanh(sum_r * 0.85_f32);
        let doc_tap = fast_tanh(raw_doc_sum * 0.70_f32);
        let env2_cv = self.voices[cur_idx].env2_value() * 5.0_f32;

        Esq1FrameOut {
            stereo: [stereo_l, stereo_r],
            raw_doc: [doc_tap, doc_tap],
            env2_cv,
        }
    }
}

// ============================================================================
// 8. Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_patch() -> Esq1Patch {
        let mut patch = Esq1Patch::default();
        patch.oscs = [OscRegs {
            oct: 0,
            semi: 0,
            fine: 0,
            wave: WaveId::Sine as u8,
            mod_srcs: 0,
            mod1_depth: 0,
            mod2_depth: 0,
        }; 3];
        patch.dcas = [DcaRegs::new(false, 0, ModSrc::Off, 0, ModSrc::Off, 0); 3];
        patch.dcas[0] = DcaRegs::new(true, 63, ModSrc::Off, 0, ModSrc::Off, 0);
        patch.filt = FilterPanRegs {
            cutoff: 127,
            reso: 0,
            key_track: 0,
            filt_srcs: 0,
            mod1_depth: 0,
            mod2_depth: 0,
            dca4_env4: 63,
            pan: 8,
            pan_mod_src: 0,
            pan_mod_amt: 0,
            mode_bits: MODE_ENV_RESET | MODE_OSC_RESET,
            glide: 0,
        };
        patch.lfos = [LfoRegs::new(63, 0, 0, 0, LfoWave::Triangle, false, false, ModSrc::Off); 3];
        patch.envs = [EnvRegs::new(0, 0, 0, 0, 0, 0, 0, 0, 0, 0); 4];
        patch.envs[3] = EnvRegs::new(63, 63, 63, 0, 0, 0, 0, 0, 0, 0);
        patch
    }

    #[test]
    fn modular_bank_matches_voice_mix_and_raw_taps_with_sync_am_and_cv() {
        for sr in [8_000.0, 44_100.0, 96_000.0] {
            for mode in [0, MODE_SYNC, MODE_AM, MODE_SYNC | MODE_AM] {
                let mut patch = plain_patch();
                patch.filt.mode_bits |= mode;
                patch.oscs[1].semi = 7;
                patch.oscs[2].oct = -1;
                patch.oscs[1].mod_srcs = pack_srcs(ModSrc::Wheel, ModSrc::Off);
                patch.oscs[1].mod1_depth = 11;
                patch.dcas[1] = DcaRegs::new(true, 32, ModSrc::Press, 20, ModSrc::Off, 0);
                patch.dcas[2] = patch.dcas[0];
                let aux = VoiceAuxMod { wheel: 0.5, press: 1.0, ..Default::default() };
                let mut voice = Esq1Voice::default();
                voice.note_on(66.0, 1.0, &patch);
                let mut bank = components::Components::default();
                for _ in 0..1024 {
                    let (_, mix) = voice.step_voice(&patch, &aux, sr);
                    let taps = bank.bank(&patch, [ModSrc::Wheel as u8, ModSrc::Press as u8],
                        [Some(0.5), None, Some(5.0), Some(10.0)], sr);
                    assert_eq!(taps[0], mix);
                    assert_eq!(taps[1..], voice.doc_zoh.map(|x| x as f32 / 128.0));
                }
            }
        }
    }

    #[test]
    fn patch_validation_rejects_reserved_bits_and_out_of_range_registers() {
        let mut patch = plain_patch();
        patch.oscs[0].semi = -1;
        patch.oscs[1].semi = 12;
        patch.oscs[2].wave = 255;
        patch.dcas[0].level_en = 0xff;
        patch.filt.mode_bits = 0xff;
        patch.filt.pan = 255;
        patch.envs[2].l2 = -128;
        assert!(!patch.is_valid());
        let clean = patch.sanitized();
        assert!(clean.is_valid());
        assert_eq!(clean.oscs[0].semi, 0);
        assert_eq!(clean.oscs[1].semi, 11);
        assert_eq!(clean.filt.mode_bits, 0x3f);
        assert_eq!(clean.filt.pan, 15);
        assert_eq!(clean.envs[2].l2, -63);
        assert_eq!(core::mem::size_of::<Esq1Patch>(), 96);
        assert!(core::mem::size_of::<Esq1LaneVoice>() <= 256);
    }

    #[test]
    fn note_frequency_and_saturator_are_bounded_and_accurate() {
        for step in 0..=1270 {
            let note = step as f32 * 0.1;
            let reference = 440.0_f32 * 2.0_f32.powf((note - 69.0) / 12.0);
            assert!((midi_note_to_hz(note) / reference - 1.0).abs() < 0.000_02);
        }
        assert_eq!(midi_note_to_hz(f32::NAN), 0.0);
        assert!(v_oct_to_hz_c4(f32::NAN).is_finite());
        let mut previous = -1.0_f32;
        for step in -1000..=1000 {
            let value = fast_tanh(step as f32 * 0.01);
            assert!(value >= previous && (-1.0..=1.0).contains(&value));
            previous = value;
        }
        assert_eq!(fast_tanh(f32::NAN), 0.0);
        assert_eq!(fast_tanh(f32::INFINITY), 1.0);
        assert_eq!(fast_tanh(f32::NEG_INFINITY), -1.0);
    }

    #[test]
    fn oscillator_pitch_is_preserved_below_and_above_the_chip_clock() {
        let patch = plain_patch();
        for rate in [
            8_000.0_f32,
            16_000.0,
            22_050.0,
            44_100.0,
            48_000.0,
            96_000.0,
        ] {
            let mut voice = Esq1Voice::default();
            voice.note_on(69.0, 1.0, &patch);
            let mut crossings = 0_i32;
            let mut previous = 0.0_f32;
            for _ in 0..(rate as usize / 2) {
                let (_, raw) = voice.step_voice(&patch, &VoiceAuxMod::neutral(), rate);
                if previous <= 0.0 && raw > 0.0 {
                    crossings += 1;
                }
                previous = raw;
                assert!((0.0..1.0).contains(&voice.doc_clock));
            }
            assert!(
                (crossings - 220).abs() <= 1,
                "rate {rate}: {crossings} cycles of A4"
            );
        }
    }

    #[test]
    fn releases_do_not_cross_zero_or_leave_a_limit_cycle() {
        for rate in [8_000.0_f32, 44_100.0, 48_000.0, 96_000.0] {
            for sign in [-1.0_f32, 1.0] {
                for initial in [0.005_f32, 0.04, 1.0] {
                    let mut envelope = EnvState {
                        stage: 5,
                        level: sign * initial,
                        vel_scale: 1.0,
                    };
                    let regs = EnvRegs::new(63, 63, 63, 0, 0, 0, 0, 0, 0, 0);
                    let mut previous = initial;
                    for _ in 0..(rate as usize / 10) {
                        let value = envelope.step(&regs, false, false, 1.0, 0.0, 1.0, 1.0 / rate);
                        assert!(value * sign >= 0.0 && value.abs() <= previous);
                        previous = value.abs();
                    }
                    assert_eq!(envelope.stage, 0);
                    assert_eq!(envelope.level, 0.0);
                }
            }
        }
    }

    #[test]
    fn env2_keeps_decaying_after_the_audio_envelope_finishes() {
        let mut patch = plain_patch();
        patch.envs[1] = EnvRegs::new(63, 63, 63, 0, 0, 0, 30, 0, 0, 0);
        let mut voice = Esq1Voice::default();
        voice.note_on(60.0, 1.0, &patch);
        for _ in 0..128 {
            voice.step_voice(&patch, &VoiceAuxMod::neutral(), 48_000.0);
        }
        voice.note_off(&patch);
        for _ in 0..512 {
            voice.step_voice(&patch, &VoiceAuxMod::neutral(), 48_000.0);
        }
        assert_eq!(voice.envs[3].stage, 0);
        assert!(voice.env2_value() > 0.0 && voice.is_active());
        for _ in 0..96_000 {
            voice.step_voice(&patch, &VoiceAuxMod::neutral(), 48_000.0);
        }
        assert!(!voice.is_active());
        assert_eq!(voice.env2_value(), 0.0);
    }

    #[test]
    fn center_pan_is_equal_and_endpoints_are_hard_panned() {
        for step in 0..=1000 {
            let pan = step as f32 / 500.0 - 1.0;
            let [l, r] = pan_gains(pan);
            assert!((l * l + r * r - 1.0).abs() < 0.000_02);
        }
        for pan in [0, 8, 15] {
            let mut patch = plain_patch();
            patch.filt.pan = pan;
            let mut voice = Esq1Voice::with_card_trim(0.015, 123);
            voice.note_on(60.0, 1.0, &patch);
            let mut energy = 0.0;
            for _ in 0..1024 {
                let ([l, r], _) = voice.step_voice(&patch, &VoiceAuxMod::neutral(), 48_000.0);
                match pan {
                    0 => assert_eq!(r, 0.0),
                    8 => assert_eq!(l.to_bits(), r.to_bits()),
                    _ => assert_eq!(l, 0.0),
                }
                energy += l * l + r * r;
            }
            assert!(energy > 0.1);
        }
    }

    #[test]
    fn high_gate_retrigger_restarts_but_an_ordinary_tie_preserves_the_envelope() {
        let patch = plain_patch();
        let mut lane = Esq1LaneVoice::default();
        for _ in 0..128 {
            lane.step_lane(
                &patch,
                0.0,
                60.0,
                true,
                1.0,
                None,
                &DEFAULT_MACROS,
                48_000.0,
            );
        }
        assert_eq!(lane.voice.envs[3].level, 1.0);
        lane.step_lane_triggered(
            &patch,
            0.0,
            64.0,
            true,
            false,
            1.0,
            None,
            &DEFAULT_MACROS,
            48_000.0,
        );
        assert_eq!(lane.voice.envs[3].level, 1.0);
        lane.step_lane_triggered(
            &patch,
            0.0,
            67.0,
            true,
            true,
            1.0,
            None,
            &DEFAULT_MACROS,
            48_000.0,
        );
        assert!(lane.voice.envs[3].level > 0.0 && lane.voice.envs[3].level < 0.1);
        assert_eq!(lane.voice.target_pitch_semi, 67.0);
    }

    #[test]
    fn forced_poly_retriggers_rotate_once_and_release_the_previous_gate() {
        let patch = plain_patch();
        let mut poly = Esq1PolySynth::default();
        for index in 0..20 {
            poly.step_patchbay_event(
                &patch,
                None,
                Some(10.0),
                Some(0.0),
                None,
                None,
                None,
                false,
                48_000.0,
                true,
            );
            assert_eq!(poly.active_voice as usize, index % ESQ1_POLY_VOICES);
            assert_eq!(poly.voices.iter().filter(|voice| voice.gate).count(), 1);
        }
        poly.step_patchbay(
            &patch,
            None,
            Some(0.0),
            None,
            None,
            None,
            None,
            false,
            48_000.0,
        );
        assert!(poly.voices.iter().all(|voice| !voice.gate));
        for _ in 0..8192 {
            poly.step_patchbay(
                &patch,
                None,
                Some(0.0),
                None,
                None,
                None,
                None,
                false,
                48_000.0,
            );
        }
        assert!(!poly.active());
    }

    #[test]
    fn mono_note_releases_other_cards_and_invalid_notes_do_not_allocate() {
        let mut patch = plain_patch();
        let mut poly = Esq1PolySynth::default();
        poly.trigger_note(60.0, 0.0, &patch);
        poly.trigger_note(f32::NAN, 1.0, &patch);
        assert!(!poly.active());
        assert_eq!(poly.next_voice, 0);
        for note in 60..68 {
            poly.trigger_note(note as f32, 1.0, &patch);
        }
        patch.filt.mode_bits |= MODE_MONO;
        assert_eq!(poly.trigger_note(72.0, 1.0, &patch), 0);
        assert!(poly.voices[0].gate);
        assert!(poly.voices[1..].iter().all(|voice| !voice.gate));
    }

    #[test]
    fn external_audio_requires_an_envelope_and_respects_dca4_level() {
        let mut patch = plain_patch();
        patch.dcas = [DcaRegs::new(false, 0, ModSrc::Off, 0, ModSrc::Off, 0); 3];
        let aux = VoiceAuxMod {
            ext_audio_in: 0.25,
            ..VoiceAuxMod::neutral()
        };
        let mut voice = Esq1Voice::default();
        for _ in 0..1024 {
            assert_eq!(voice.step_voice(&patch, &aux, 48_000.0), ([0.0; 2], 0.0));
        }
        voice.note_on(60.0, 1.0, &patch);
        let mut energy = 0.0_f32;
        for _ in 0..1024 {
            let (frame, raw) = voice.step_voice(&patch, &aux, 48_000.0);
            assert_eq!(raw, 0.0);
            energy += frame[0] * frame[0];
        }
        assert!(energy > 0.1);
        patch.filt.dca4_env4 = 0;
        assert_eq!(voice.step_voice(&patch, &aux, 48_000.0).0, [0.0; 2]);
        voice.note_off(&patch);
        for _ in 0..1024 {
            voice.step_voice(&patch, &aux, 48_000.0);
        }
        patch.filt.dca4_env4 = 63;
        assert_eq!(voice.step_voice(&patch, &aux, 48_000.0), ([0.0; 2], 0.0));
    }

    #[test]
    fn lfo_cross_modulation_uses_prior_outputs_and_idle_time_keeps_running() {
        let mut patch = plain_patch();
        patch.lfos[0] = LfoRegs::new(0, 0, 0, 0, LfoWave::Square, false, false, ModSrc::Lfo2);
        patch.lfos[1] = LfoRegs::new(0, 63, 63, 0, LfoWave::Square, false, false, ModSrc::Off);
        let mut voice = Esq1Voice::default();
        voice.step_voice(&patch, &VoiceAuxMod::neutral(), 48_000.0);
        assert_eq!(voice.lfos[0].value, 0.0);
        assert_eq!(voice.lfos[1].value, 1.0);
        voice.step_voice(&patch, &VoiceAuxMod::neutral(), 48_000.0);
        assert_eq!(voice.lfos[0].value, 1.0);
        let phase = voice.lfos[0].phase;
        for _ in 0..1024 {
            voice.step_voice(&patch, &VoiceAuxMod::neutral(), 48_000.0);
        }
        assert!(voice.lfos[0].phase > phase);
        assert!(!voice.is_active());
    }

    #[test]
    fn wheel_pedal_and_pressure_reach_both_host_wrappers() {
        for (control, source) in [ModSrc::Wheel, ModSrc::Pedal, ModSrc::Press]
            .into_iter()
            .enumerate()
        {
            let mut patch = plain_patch();
            patch.oscs[0].wave = WaveId::Saw as u8;
            patch.filt.cutoff = 24;
            patch.filt.filt_srcs = pack_srcs(source, ModSrc::Off);
            patch.filt.mod1_depth = 63;
            let mut performance = [0.0_f32; 3];
            performance[control] = 1.0;
            let mut lanes = [Esq1LaneVoice::default(); 2];
            let mut pools = [Esq1PolySynth::default(); 2];
            let mut differences = [0.0_f32; 2];
            for frame in 0..2048 {
                let a = lanes[0].step_lane_triggered_with_performance(
                    &patch,
                    0.0,
                    60.0,
                    true,
                    frame == 0,
                    1.0,
                    None,
                    &DEFAULT_MACROS,
                    48_000.0,
                    [0.0; 3],
                );
                let b = lanes[1].step_lane_triggered_with_performance(
                    &patch,
                    0.0,
                    60.0,
                    true,
                    frame == 0,
                    1.0,
                    None,
                    &DEFAULT_MACROS,
                    48_000.0,
                    performance,
                );
                differences[0] += (a[0] - b[0]).abs();
                let a = pools[0].step_patchbay_event_with_performance(
                    &patch,
                    None,
                    Some(10.0),
                    None,
                    None,
                    None,
                    None,
                    false,
                    48_000.0,
                    frame == 0,
                    [0.0; 3],
                );
                let b = pools[1].step_patchbay_event_with_performance(
                    &patch,
                    None,
                    Some(10.0),
                    None,
                    None,
                    None,
                    None,
                    false,
                    48_000.0,
                    frame == 0,
                    performance,
                );
                differences[1] += (a.stereo[0] - b.stereo[0]).abs();
            }
            assert!(
                differences.iter().all(|value| *value > 1.0),
                "{source:?}: {differences:?}"
            );
        }
    }

    #[test]
    fn reset_replays_noise_deterministically_and_default_aux_is_neutral() {
        let mut patch = plain_patch();
        patch.oscs[0].wave = WaveId::Noise2 as u8;
        let mut voice = Esq1Voice::with_card_trim(0.015, 123);
        voice.note_on(60.0, 1.0, &patch);
        let reference: [[f32; 2]; 512] = core::array::from_fn(|_| {
            voice
                .step_voice(&patch, &VoiceAuxMod::default(), 48_000.0)
                .0
        });
        for _ in 0..2048 {
            voice.step_voice(&patch, &VoiceAuxMod::neutral(), 48_000.0);
        }
        voice.reset();
        voice.note_on(60.0, 1.0, &patch);
        for expected in reference {
            assert_eq!(
                voice
                    .step_voice(&patch, &VoiceAuxMod::neutral(), 48_000.0)
                    .0,
                expected
            );
        }
    }

    #[test]
    fn malformed_runtime_values_stay_finite_and_recover() {
        let patch = plain_patch();
        let bad_values = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::MAX,
            -f32::MAX,
            0.0,
        ];
        let mut voice = Esq1Voice::default();
        voice.note_on(60.0, 1.0, &patch);
        let mut poly = Esq1PolySynth::default();
        for value in bad_values {
            let aux = VoiceAuxMod {
                cutoff_offset_semi: value,
                reso_override: Some(value),
                osc2_semi_offset: value,
                env_mod_scale: value,
                decay_time_mul: value,
                lfo_pan_boost: value,
                ext_audio_in: value,
                wheel: value,
                pedal: value,
                xctrl_bipolar: value,
                press: value,
                ..VoiceAuxMod::neutral()
            };
            for _ in 0..64 {
                let (frame, raw) = voice.step_voice(&patch, &aux, value);
                assert!(frame.iter().all(|sample| sample.is_finite()) && raw.is_finite());
                let frame = poly.step_patchbay_event_with_performance(
                    &patch,
                    Some([value; 2]),
                    Some(10.0),
                    Some(value),
                    Some(value),
                    Some(value),
                    Some(255),
                    true,
                    value,
                    false,
                    [value; 3],
                );
                assert!(frame.stereo.iter().all(|sample| sample.is_finite()));
                assert!(frame.raw_doc.iter().all(|sample| sample.is_finite()));
                assert!(frame.env2_cv.is_finite());
            }
        }
        let mut lanes = [Esq1LaneVoice::default(); 2];
        for _ in 0..512 {
            let valid = lanes[0].step_lane(
                &patch,
                0.8,
                60.0,
                true,
                1.0,
                None,
                &DEFAULT_MACROS,
                48_000.0,
            );
            let bad =
                lanes[1].step_lane(&patch, 0.8, 60.0, true, 1.0, None, &[f32::NAN; 8], 48_000.0);
            assert_eq!(valid, bad);
        }
        let mut filter = Cem3379Filter { s: [f32::NAN; 4] };
        assert_eq!(filter.step(0.0, 1000.0, 0.0, 48_000.0), 0.0);
    }

    #[test]
    fn zero_or_invalid_velocity_does_not_start_a_lane_voice() {
        let patch = plain_patch();
        for velocity in [0.0_f32, -1.0, f32::NAN, f32::INFINITY] {
            let mut lane = Esq1LaneVoice::default();
            for frame in 0..128 {
                assert_eq!(
                    lane.step_lane_triggered(
                        &patch,
                        1.0,
                        60.0,
                        true,
                        frame == 0,
                        velocity,
                        None,
                        &DEFAULT_MACROS,
                        48_000.0
                    ),
                    [0.0; 2]
                );
            }
            assert!(!lane.active());
        }
    }

    #[test]
    fn sync_and_am_have_distinct_signal_paths_and_preserve_other_mode_bits() {
        let mut patch = plain_patch();
        patch.oscs[0].wave = WaveId::Saw as u8;
        patch.oscs[1].semi = 7;
        patch.oscs[1].wave = WaveId::Square as u8;
        patch.dcas[0] = DcaRegs::new(true, 40, ModSrc::Off, 0, ModSrc::Off, 0);
        patch.dcas[1] = DcaRegs::new(true, 63, ModSrc::Off, 0, ModSrc::Off, 0);
        let mut voices = [Esq1Voice::default(); 3];
        for voice in &mut voices {
            voice.note_on(60.0, 1.0, &patch);
        }
        let aux = [
            VoiceAuxMod::neutral(),
            VoiceAuxMod {
                xmod_override: Some(MODE_SYNC),
                ..VoiceAuxMod::neutral()
            },
            VoiceAuxMod {
                xmod_override: Some(MODE_AM),
                ..VoiceAuxMod::neutral()
            },
        ];
        let mut differences = [0.0_f32; 3];
        for _ in 0..4096 {
            let raw: [f32; 3] =
                core::array::from_fn(|i| voices[i].step_voice(&patch, &aux[i], 48_000.0).1);
            differences[0] += (raw[0] - raw[1]).abs();
            differences[1] += (raw[0] - raw[2]).abs();
            differences[2] += (raw[1] - raw[2]).abs();
        }
        assert!(
            differences.iter().all(|difference| *difference > 5.0),
            "{differences:?}"
        );
        assert!(voices.iter().all(|voice| voice.gate));
        assert!(voices.iter().all(|voice| voice.envs[3].stage == 4));
    }

    #[test]
    fn patch_is_exact_96_bytes_and_all_32_rodata_waves_have_energy() {
        assert_eq!(core::mem::size_of::<Esq1Patch>(), 96);
        assert!(core::mem::size_of::<Esq1LaneVoice>() <= 256);

        for (idx, table) in ESQ1_WAVE_ROM.iter().enumerate() {
            let energy: i32 = table.iter().map(|&s| (s as i32) * (s as i32)).sum();
            assert!(
                energy > 10_000,
                "wave {} ({}) had low energy {}",
                idx,
                WaveId::from_u8(idx as u8).label(),
                energy
            );
        }
    }

    #[test]
    fn all_eight_presets_render_finite_audio_and_respond_to_am_sync_and_bytebus() {
        for preset in Esq1Preset::ALL {
            let patch = preset.patch();
            assert!(
                patch.is_valid(),
                "preset {:?} failed sanitize check",
                preset
            );

            let mut lane = Esq1LaneVoice::default();
            let macros = [
                0.5_f32, 0.2_f32, 0.0_f32, 0.5_f32, 0.25_f32, 0.5_f32, 0.5_f32, 0.5_f32,
            ];
            let mut energy = 0.0_f32;
            let mut mean = 0.0_f32;
            for n in 0..4_096 {
                let gate = n < 2_400;
                let [l, r] = lane.step_lane(
                    &patch,
                    0.8_f32,
                    48.0_f32,
                    gate,
                    0.95_f32,
                    Some(0xB4),
                    &macros,
                    48_000.0_f32,
                );
                assert!(l.is_finite() && r.is_finite());
                energy += l * l + r * r;
                mean += 0.5_f32 * (l + r);
            }
            assert!(
                energy > 0.05_f32,
                "preset {:?} energy too low: {}",
                preset,
                energy
            );
            assert!(
                (mean / 4_096.0_f32).abs() < 0.15_f32,
                "preset {:?} excessive DC",
                preset
            );
        }

        // Verify ByteBus XCtrl audibly modulates ByteBusXCtrlMatrix
        let p_bus = Esq1Preset::ByteBusXCtrlMatrix.patch();
        let macros = [
            0.5_f32, 0.2_f32, 0.0_f32, 0.5_f32, 0.25_f32, 0.5_f32, 0.5_f32, 0.5_f32,
        ];
        let mut v_lo = Esq1LaneVoice::default();
        let mut v_hi = Esq1LaneVoice::default();
        let mut diff = 0.0_f32;
        for n in 0..1_024 {
            let a = v_lo.step_lane(
                &p_bus,
                0.8_f32,
                60.0_f32,
                n < 900,
                1.0_f32,
                Some(0x08),
                &macros,
                48_000.0_f32,
            );
            let b = v_hi.step_lane(
                &p_bus,
                0.8_f32,
                60.0_f32,
                n < 900,
                1.0_f32,
                Some(0xF4),
                &macros,
                48_000.0_f32,
            );
            diff += (a[0] - b[0]).abs() + (a[1] - b[1]).abs();
        }
        assert!(
            diff > 1.0_f32,
            "ModSrc::XCtrl must respond to Harriot ByteBus word: diff={diff}"
        );
    }

    #[test]
    fn poly_synth_rotates_across_all_eight_cem3379_voice_cards() {
        let mut poly = Esq1PolySynth::default();
        let patch = Esq1Preset::AmBellEpiano.patch();
        for expected in 0..ESQ1_POLY_VOICES {
            let slot = poly.trigger_note(60.0_f32 + (expected as f32), 0.9_f32, &patch);
            assert_eq!(slot, expected);
        }
        assert_eq!(poly.trigger_note(72.0_f32, 0.9_f32, &patch), 0);

        let mut doc_energy = 0.0_f32;
        let mut stereo_energy = 0.0_f32;
        for i in 0..1_024 {
            let gate_v = if (i % 256) < 128 { 8.0_f32 } else { 0.0_f32 };
            let out = poly.step_patchbay(
                &patch,
                None,
                Some(gate_v),
                Some(0.25_f32),
                Some(0.5_f32),
                None,
                Some(0x99),
                false,
                48_000.0_f32,
            );
            assert!(
                out.stereo[0].is_finite()
                    && out.stereo[1].is_finite()
                    && out.raw_doc[0].is_finite()
                    && out.env2_cv.is_finite()
            );
            stereo_energy += out.stereo[0] * out.stereo[0] + out.stereo[1] * out.stereo[1];
            doc_energy += out.raw_doc[0] * out.raw_doc[0];
        }
        assert!(stereo_energy > 0.05_f32 && doc_energy > 0.05_f32);
    }
}

#[cfg(test)]
mod focused_tests {
    use super::*;

    #[test]
    fn presets_are_valid() {
        assert!(Esq1Preset::SizzlyPulseBass.patch().is_valid());
        assert!(Esq1Preset::AmBellEpiano.patch().is_valid());
        assert!(Esq1Preset::TornFormantSync.patch().is_valid());
        assert!(Esq1Preset::CurtisBrassPad.patch().is_valid());
    }

    #[test]
    fn sanitized_is_idempotent_and_valid() {
        let once = Esq1Preset::SizzlyPulseBass.patch().sanitized();
        assert_eq!(once, once.sanitized());
        assert!(once.is_valid());
    }

    #[test]
    fn sanitized_preserves_patch_type_across_presets() {
        let s = Esq1Preset::AmBellEpiano.patch().sanitized();
        assert!(s.is_valid());
    }
}

pub(crate) mod components;
