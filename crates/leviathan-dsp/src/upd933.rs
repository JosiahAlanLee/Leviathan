// SPDX-License-Identifier: BSD-3-Clause
// Allocation-free, no_std-compatible Rust adaptation of the NEC/Casio uPD933 Phase
// Distortion synthesis IC and Leviathan CZPD chip-mode voice driver.
//
// Hardware architecture, register bitfields, lookup-table equations, and
// cross-voice modulation ordering follow Devin Acker's BSD-3-Clause MAME
// reference (`src/devices/sound/upd933.h` and `src/devices/sound/upd933.cpp`).
// Upstream copyright holder: Devin Acker. See UPD933-LICENSE.txt for the
// BSD-3-Clause redistribution terms. Hardware parity has not been established.

#![allow(clippy::excessive_precision)]

/// Nominal Casio CZ master clock driving a uPD933 (`4.48 MHz`).
pub const MASTER_CLOCK_HZ: u32 = 4_480_000;

/// Master clock cycles per output sample (`4_480_000 / 112 = 40_000 Hz`).
pub const CLOCKS_PER_SAMPLE: u32 = 112;

/// Native uPD933 output sample rate at nominal `4.48 MHz` clock (`40 kHz`).
pub const CHIP_SAMPLE_RATE_HZ: u32 = MASTER_CLOCK_HZ / CLOCKS_PER_SAMPLE;

/// Voices per uPD933 IC.
pub const VOICE_COUNT: usize = 8;

/// Hardware voice execution order. Each odd voice ("Line 1") immediately
/// precedes its paired even voice ("Line 2") so `last_sample` feeds ring
/// modulation, mute-negation, and cross-voice pitch modulation.
pub const VOICE_MAP: [usize; VOICE_COUNT] = [5, 0, 7, 2, 1, 4, 3, 6];

/// Hardware `(line_1_odd, line_2_even)` voice pairs in execution order.
pub const LINE_PAIRS: [(usize, usize); 4] = [(5, 0), (7, 2), (1, 4), (3, 6)];

pub const NOTE_SHIFT: u32 = 9;
pub const PITCH_SHIFT: u32 = 20;
pub const PITCH_FINE_SHIFT: u32 = 12;
pub const VOLUME_SHIFT: u32 = 12;

pub const ENV_DCA_SHIFT: u32 = 16;
pub const ENV_DCW_SHIFT: u32 = 16;
pub const ENV_DCO_SHIFT: u32 = 11;

pub const DCA_TARGET_SHIFT: u32 = ENV_DCA_SHIFT + 2;
pub const DCW_TARGET_SHIFT: u32 = ENV_DCW_SHIFT + 3;
pub const DCO_TARGET_SHIFT: u32 = ENV_DCO_SHIFT + 5;
pub const DCO_UNIT_SHIFT: u32 = 5;

const SINC_PHASES: usize = 64;
const SINC_TAPS: usize = 16;

// ============================================================================
// Pure-integer Q62 compile-time lookup tables (.rodata, zero heap/libm)
// ============================================================================

const Q62_ONE: i128 = 1i128 << 62;
const Q62_HALF: i128 = 1i128 << 61;
const Q62_PI: i128 = 14_488_038_916_154_245_685;
const Q62_TWO_PI: i128 = 28_976_077_832_308_491_370;
const Q62_HALF_PI: i128 = 7_244_019_458_077_122_842;
const Q62_LN2: i128 = 3_196_577_161_300_663_915;

#[inline]
const fn mul_q62_round(a: i128, b: i128) -> i128 {
    let a_hi = a >> 31;
    let a_lo = a - (a_hi << 31);
    let b_hi = b >> 31;
    let b_lo = b - (b_hi << 31);
    let hi = a_hi * b_hi;
    let mid = a_hi * b_lo + a_lo * b_hi;
    let lo = a_lo * b_lo;
    let mid_lo = mid & ((1i128 << 31) - 1);
    let carry = ((mid_lo << 31) + lo + Q62_HALF) >> 62;
    hi + (mid >> 31) + carry
}

const fn cos_q62(mut theta: i128) -> i128 {
    if theta < 0 {
        theta = -theta;
    }
    while theta > Q62_TWO_PI {
        theta -= Q62_TWO_PI;
    }
    if theta > Q62_PI {
        theta = Q62_TWO_PI - theta;
    }
    let neg = theta > Q62_HALF_PI;
    let x = if neg { Q62_PI - theta } else { theta };
    let x2 = mul_q62_round(x, x);
    let mut sum = Q62_ONE;
    let mut term = Q62_ONE;
    let mut k: i128 = 1;
    while k <= 14 {
        let denom = (2 * k - 1) * (2 * k);
        term = -mul_q62_round(term, x2) / denom;
        sum += term;
        k += 1;
    }
    if neg { -sum } else { sum }
}

const fn sin_q62(mut theta: i128) -> i128 {
    let mut neg = false;
    if theta < 0 {
        theta = -theta;
        neg = true;
    }
    while theta > Q62_TWO_PI {
        theta -= Q62_TWO_PI;
    }
    if theta > Q62_PI {
        theta -= Q62_PI;
        neg = !neg;
    }
    if theta > Q62_HALF_PI {
        theta = Q62_PI - theta;
    }
    let x2 = mul_q62_round(theta, theta);
    let mut sum = theta;
    let mut term = theta;
    let mut k: i128 = 1;
    while k <= 14 {
        let denom = (2 * k) * (2 * k + 1);
        term = -mul_q62_round(term, x2) / denom;
        sum += term;
        k += 1;
    }
    if neg { -sum } else { sum }
}

const fn exp2_rat_q62(num: i128, den: i128) -> i128 {
    let mut q = num / den;
    let mut r = num % den;
    if r < 0 {
        r += den;
        q -= 1;
    }
    if r == 0 {
        return if q >= 0 {
            Q62_ONE << (q as u32)
        } else {
            Q62_ONE >> ((-q) as u32)
        };
    }
    let x = (Q62_LN2 * r + (den / 2)) / den;
    let mut sum = Q62_ONE;
    let mut term = Q62_ONE;
    let mut k: i128 = 1;
    while k <= 22 {
        term = (mul_q62_round(term, x) + (k / 2)) / k;
        sum += term;
        k += 1;
    }
    if q >= 0 {
        sum << (q as u32)
    } else {
        (sum + (1i128 << ((-q - 1) as u32))) >> ((-q) as u32)
    }
}

const fn build_cosine_half(offset: usize) -> [u16; 0x400] {
    let mut out = [0u16; 0x400];
    let mut idx = 0;
    while idx < 0x400 {
        let i = (offset + idx) as i128;
        let theta = (Q62_TWO_PI * i + 0x3ff) / 0x7ff;
        let c = cos_q62(theta);
        let num = 0xfff_i128 * (Q62_ONE - c);
        out[idx] = (num >> 63) as u16;
        idx += 1;
    }
    out
}

const fn build_pitch_lut() -> [u32; 0x80] {
    let mut out = [0u32; 0x80];
    let mut i = 0;
    while i < 0x80 {
        // A4 = note 62 = 442.0 Hz at 40 kHz:
        // (1 << 20) * (442 * 2^((i - 62)/12) * 2048 / 40000)
        // Shift +6 octaves inside exp2 so all exponents are positive before scaling.
        let p2_up6 = exp2_rat_q62((i as i128) + 10, 12);
        let scaled = (p2_up6 * 14_831_058_944_i128) / 625;
        out[i] = (scaled >> (62 + 6)) as u32;
        i += 1;
    }
    out
}

const fn build_pitch_fine_lut() -> [u16; 0x200] {
    let mut out = [0u16; 0x200];
    let mut i = 0;
    while i < 0x200 {
        let p2 = exp2_rat_q62(i as i128, 12 * 0x200);
        let diff = p2 - Q62_ONE;
        out[i] = ((diff << 12) >> 62) as u16;
        i += 1;
    }
    out
}

const fn build_volume_lut() -> [u16; 0x200] {
    let mut out = [0u16; 0x200];
    let mut i = 1;
    while i < 0x200 {
        let p2 = exp2_rat_q62(13 * (i as i128), 0x1ff);
        out[i] = (p2 >> 62) as u16;
        i += 1;
    }
    out
}

static COSINE_LO: [u16; 0x400] = build_cosine_half(0);
static COSINE_HI: [u16; 0x400] = build_cosine_half(0x400);
static PITCH_LUT: [u32; 0x80] = build_pitch_lut();
static PITCH_FINE_LUT: [u16; 0x200] = build_pitch_fine_lut();
static VOLUME_LUT: [u16; 0x200] = build_volume_lut();

#[inline]
pub fn cosine_lut(index: usize) -> u16 {
    let masked = index & 0x7ff;
    if masked < 0x400 {
        COSINE_LO[masked]
    } else {
        COSINE_HI[masked - 0x400]
    }
}

#[inline]
pub fn pitch_lut(note: usize) -> u32 {
    PITCH_LUT[note & 0x7f]
}

#[inline]
pub fn pitch_fine_lut(fine: usize) -> u16 {
    PITCH_FINE_LUT[fine & 0x1ff]
}

#[inline]
pub fn volume_lut(volume: usize) -> u16 {
    VOLUME_LUT[volume & 0x1ff]
}

// ============================================================================
// Polyphase 16-tap Q14 Blackman-windowed sinc table for 40 kHz reconstruction
// ============================================================================

const fn build_sinc_half(phase_offset: usize, fc_num: i128) -> [[i16; SINC_TAPS]; SINC_PHASES / 2] {
    let mut table = [[0i16; SINC_TAPS]; SINC_PHASES / 2];
    // Cutoff in hundredths of cycles per native sample. Lower host rates
    // use conservative bands; 16 taps are a modest reconstruction filter.
    let fc_den: i128 = 100;
    let half_taps = (SINC_TAPS / 2) as i128; // 8
    let mut p = 0;
    while p < SINC_PHASES / 2 {
        let phase = (phase_offset + p) as i128;
        let mut raw = [0i128; SINC_TAPS];
        let mut sum: i128 = 0;
        let mut t = 0;
        while t < SINC_TAPS {
            // Delay relative to center tap (t = 7..8): x = (t - 7) - phase / 64
            let x_q6 = ((t as i128 - (half_taps - 1)) * (SINC_PHASES as i128)) - phase;
            let sinc_q62 = if x_q6 == 0 {
                (2 * fc_num * Q62_ONE) / fc_den
            } else {
                let arg = (2 * fc_num * Q62_PI * x_q6) / (fc_den * (SINC_PHASES as i128));
                let s = sin_q62(arg);
                let denom = (Q62_PI * x_q6) / (SINC_PHASES as i128);
                mul_q62_round(s, (Q62_ONE << 30) / (denom >> 32))
            };
            // Blackman window over span [0, SINC_TAPS]: pos_q6 = t * 64 + (64 - phase) in [0, 1024]
            let pos_q6 = (t as i128) * (SINC_PHASES as i128) + ((SINC_PHASES as i128) - phase);
            let span_q6 = (SINC_TAPS * SINC_PHASES) as i128;
            let w_arg1 = (Q62_TWO_PI * pos_q6) / span_q6;
            let w_arg2 = 2 * w_arg1;
            let win_q62 = (42 * Q62_ONE - 50 * cos_q62(w_arg1) + 8 * cos_q62(w_arg2)) / 100;
            let coeff = mul_q62_round(sinc_q62, win_q62) >> 30; // Q32
            raw[t] = coeff;
            sum += coeff;
            t += 1;
        }
        let mut q_sum: i32 = 0;
        let mut t2 = 0;
        while t2 < SINC_TAPS {
            let q14 = ((raw[t2] * 16_384) + (sum / 2)) / sum;
            table[p][t2] = q14 as i16;
            q_sum += q14 as i32;
            t2 += 1;
        }
        // Guarantee exact unit DC gain (16384 in Q14) on every fractional phase
        table[p][SINC_TAPS / 2 - 1] += (16_384 - q_sum) as i16;
        p += 1;
    }
    table
}

static SINC_LO: [[i16; SINC_TAPS]; SINC_PHASES / 2] = build_sinc_half(0, 46);
static SINC_HI: [[i16; SINC_TAPS]; SINC_PHASES / 2] = build_sinc_half(SINC_PHASES / 2, 46);
static SINC_LOW_LO: [[i16; SINC_TAPS]; SINC_PHASES / 2] = build_sinc_half(0, 7);
static SINC_LOW_HI: [[i16; SINC_TAPS]; SINC_PHASES / 2] = build_sinc_half(SINC_PHASES / 2, 7);
static SINC_MID_LO: [[i16; SINC_TAPS]; SINC_PHASES / 2] = build_sinc_half(0, 17);
static SINC_MID_HI: [[i16; SINC_TAPS]; SINC_PHASES / 2] = build_sinc_half(SINC_PHASES / 2, 17);
static SINC_UPPER_LO: [[i16; SINC_TAPS]; SINC_PHASES / 2] = build_sinc_half(0, 34);
static SINC_UPPER_HI: [[i16; SINC_TAPS]; SINC_PHASES / 2] = build_sinc_half(SINC_PHASES / 2, 34);

#[inline]
fn sinc_phase_row(phase: usize, host_rate: f32) -> &'static [i16; SINC_TAPS] {
    let (lo, hi) = if host_rate < 16_000.0 {
        (&SINC_LOW_LO, &SINC_LOW_HI)
    } else if host_rate < 32_000.0 {
        (&SINC_MID_LO, &SINC_MID_HI)
    } else if host_rate < 40_000.0 {
        (&SINC_UPPER_LO, &SINC_UPPER_HI)
    } else {
        (&SINC_LO, &SINC_HI)
    };
    let p = phase & (SINC_PHASES - 1);
    if p < SINC_PHASES / 2 { &lo[p] } else { &hi[p - SINC_PHASES / 2] }
}

// ============================================================================
// NEC/Casio uPD933 Register & Hardware Core
// ============================================================================

/// Identifies which of the three per-voice hardware envelopes asserted an IRQ.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upd933IrqEnv {
    Dco = 0,
    Dcw = 1,
    Dca = 2,
}

/// Decodes a status byte returned by `Upd933Core::read_byte()` (`CS == 0`)
/// using the hardware unary prefix encoding:
/// - `DCA`: `0000_vvv1` (`1 | (v << 1)`)
/// - `DCW`: `000v_vv10` (`2 | (v << 2)`)
/// - `DCO`: `00vv_v100` (`4 | (v << 3)`)
#[inline]
pub const fn decode_irq_status(status: u8) -> Option<(Upd933IrqEnv, usize)> {
    if status == 0 || (status & 0xc0) != 0 {
        return None;
    }
    if (status & 1) != 0 {
        if (status & 0xf0) != 0 {
            None
        } else {
            Some((Upd933IrqEnv::Dca, ((status >> 1) & 7) as usize))
        }
    } else if (status & 2) != 0 {
        if (status & 0xe0) != 0 {
            None
        } else {
            Some((Upd933IrqEnv::Dcw, ((status >> 2) & 7) as usize))
        }
    } else if (status & 4) != 0 {
        Some((Upd933IrqEnv::Dco, ((status >> 3) & 7) as usize))
    } else {
        None
    }
}

/// Converts a 7-bit uPD933 envelope rate byte (`0..=127`) into the 32-bit
/// per-sample envelope delta: `(8 | (r & 7)) << (r >> 3)`.
#[inline]
pub const fn env_rate(data: u8) -> u32 {
    let r = data & 0x7f;
    (8u32 | ((r & 7) as u32)) << (r >> 3)
}

/// Computes the 32-bit envelope target stored by a 16-bit register write.
#[inline]
pub const fn env_target(value: u16, shift: u32, is_pitch: bool) -> u32 {
    let mask = if is_pitch { 0x3f } else { 0x7f };
    let mut target = ((value & mask) as u32) << shift;
    if is_pitch && (value & 0x40) != 0 {
        target <<= DCO_UNIT_SHIFT;
    }
    target
}

/// Returns the `0x68..=0x6f` register address whose bits `5:2` configure
/// modulation (`ring_mod`, `pitch_mod`, `mute_other`) for `even_voice`
/// (`0, 2, 4, 6`). On uPD933 silicon, even register `0x68 + v` routes its
/// modulation bits to `(v + 6) & 7`.
#[inline]
pub const fn mod_reg_for_even_voice(even_voice: usize) -> u8 {
    0x68 + (((even_voice + 2) & 7) as u8)
}

/// Callback notified whenever the uPD933 `RQ` interrupt output line changes.
pub trait Upd933IrqCallback {
    fn on_irq_change(&mut self, state: u8);
    fn on_irq_service(&mut self, _chip: &mut Upd933Core) {}
}

/// Zero-sized no-op IRQ sink for callers polling `rq_r()` or running without IRQs.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopUpd933Irq;

impl Upd933IrqCallback for NoopUpd933Irq {
    #[inline]
    fn on_irq_change(&mut self, _state: u8) {}
}

/// Hardware linear ramp envelope unit (`DCA`, `DCO`, or `DCW`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Upd933Env {
    pub rate: u32,
    pub target: u32,
    pub current: u32,
    pub direction: u8,
    pub sustain: u8,
    pub irq: u8,
    pub _pad: u8,
}

impl Default for Upd933Env {
    #[inline]
    fn default() -> Self {
        Self::NEW
    }
}

impl Upd933Env {
    pub const NEW: Self = Self {
        rate: 0,
        target: 0,
        current: 0,
        direction: 0,
        sustain: 1,
        irq: 0,
        _pad: 0,
    };

    #[inline]
    pub fn update(&mut self) {
        if self.current != self.target {
            if self.direction == 0 {
                if self.current > self.target || self.target - self.current <= self.rate {
                    self.current = self.target;
                } else {
                    self.current = self.current.wrapping_add(self.rate);
                }
            } else if self.current < self.target || self.current - self.target <= self.rate {
                self.current = self.target;
            } else {
                self.current = self.current.wrapping_sub(self.rate);
            }
        }
        if self.sustain == 0 && self.current == self.target {
            self.irq = 1;
            self.sustain = 1;
        }
    }

    /// Computes remaining samples until this envelope asserts its IRQ flag.
    #[inline]
    pub fn calc_timeout(&self, min_samples: &mut u32) -> bool {
        if self.irq != 0 {
            *min_samples = 0;
            return true;
        }
        if self.sustain != 0 || self.rate == 0 {
            return false;
        }
        let remaining = if self.direction != 0 {
            self.current.saturating_sub(self.target)
        } else {
            self.target.saturating_sub(self.current)
        };
        let mut samples = remaining / self.rate;
        if remaining % self.rate != 0 {
            samples = samples.saturating_add(1);
        }
        // A target already equal to current still latches its IRQ in update().
        // Do not signal a pending interrupt before that sample has executed.
        samples = samples.max(1);
        if samples < *min_samples {
            *min_samples = samples;
        }
        true
    }
}

/// Per-voice phase-distortion oscillator state.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Upd933Voice {
    pub position: u32,
    pub pitch_step: u32,
    pub pitch: u16,
    pub dcw_limit: u16,
    pub pm_level: i16,
    pub wave: [u8; 2],
    pub window: u8,
    pub ring_mod: u8,
    pub pitch_mod: u8,
    pub mute_other: u8,
}

impl Upd933Voice {
    pub const NEW: Self = Self {
        position: 0,
        pitch_step: 0,
        pitch: 0,
        dcw_limit: 0,
        pm_level: 0,
        wave: [0, 0],
        window: 0,
        ring_mod: 0,
        pitch_mod: 0,
        mute_other: 0,
    };
}

const VALID_REG_WORDS: usize = 52;

#[inline]
const fn reg_shadow_slot(reg: u8) -> Option<usize> {
    let bank = reg >> 3;
    let v = (reg & 7) as usize;
    match bank {
        0x00 => Some(v),
        0x02 => Some(8 + v),
        0x04 => Some(16 + v),
        0x0c => Some(24 + v),
        0x0d => Some(32 + v),
        0x13 => Some(40 + v),
        0x17 if v < 4 => Some(48 + v),
        _ => None,
    }
}

/// Complete 8-voice register-level NEC/Casio uPD933 synthesis IC.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Upd933Core {
    pub voices: [Upd933Voice; VOICE_COUNT],
    pub dca: [Upd933Env; VOICE_COUNT],
    pub dco: [Upd933Env; VOICE_COUNT],
    pub dcw: [Upd933Env; VOICE_COUNT],
    pub last_voices: [i16; VOICE_COUNT],
    reg_shadow: [u16; VALID_REG_WORDS],
    rng_state: u64,
    pub sample_count: u32,
    irq_timer: u32,
    clock_hz: u32,
    pub last_sample: i16,
    sound_data: [u8; 2],
    sound_data_pos: u8,
    cs: u8,
    id: u8,
    irq_pending: u8,
    irq_state: u8,
    timer_active: u8,
}

const _: () = assert!(core::mem::size_of::<Upd933Env>() == 16);
const _: () = assert!(core::mem::size_of::<Upd933Voice>() == 20);
const _: () = assert!(core::mem::size_of::<Upd933Core>() <= 704);

impl Default for Upd933Core {
    #[inline]
    fn default() -> Self {
        Self::new(MASTER_CLOCK_HZ)
    }
}

impl Upd933Core {
    pub const fn new(clock_hz: u32) -> Self {
        Self {
            voices: [Upd933Voice::NEW; VOICE_COUNT],
            dca: [Upd933Env::NEW; VOICE_COUNT],
            dco: [Upd933Env::NEW; VOICE_COUNT],
            dcw: [Upd933Env::NEW; VOICE_COUNT],
            last_voices: [0; VOICE_COUNT],
            reg_shadow: [0; VALID_REG_WORDS],
            rng_state: 0x0000_0933_9e37_79b9,
            sample_count: 0,
            irq_timer: 0,
            clock_hz: if clock_hz == 0 { MASTER_CLOCK_HZ } else { clock_hz },
            last_sample: 0,
            sound_data: [0; 2],
            sound_data_pos: 0,
            cs: 1,
            id: 1,
            irq_pending: 0,
            irq_state: 0,
            timer_active: 0,
        }
    }

    /// Resets all oscillators, envelopes, serial buffers, and pending IRQs
    /// while preserving `CS`, `ID`, and master clock configuration.
    pub fn reset(&mut self) {
        let mut noop = NoopUpd933Irq;
        self.reset_with_irq(&mut noop);
    }

    pub fn reset_with_irq<C: Upd933IrqCallback>(&mut self, cb: &mut C) {
        self.voices = [Upd933Voice::NEW; VOICE_COUNT];
        self.dca = [Upd933Env::NEW; VOICE_COUNT];
        self.dco = [Upd933Env::NEW; VOICE_COUNT];
        self.dcw = [Upd933Env::NEW; VOICE_COUNT];
        self.last_voices = [0; VOICE_COUNT];
        self.reg_shadow = [0; VALID_REG_WORDS];
        self.sound_data = [0; 2];
        self.sound_data_pos = 0;
        self.sample_count = 0;
        self.last_sample = 0;
        self.irq_pending = 0;
        self.irq_state = 0;
        self.timer_active = 0;
        self.irq_timer = 0;
        cb.on_irq_change(0);
    }

    #[inline]
    pub fn set_seed(&mut self, seed: u64) {
        self.rng_state = seed;
    }

    #[inline]
    pub fn set_clock_hz(&mut self, clock_hz: u32) {
        self.clock_hz = if clock_hz == 0 { MASTER_CLOCK_HZ } else { clock_hz };
    }

    #[inline]
    pub const fn sample_rate_hz(&self) -> u32 {
        self.clock_hz / CLOCKS_PER_SAMPLE
    }

    /// Reads the `RQ` interrupt output pin state (`0` or `1`).
    #[inline]
    pub const fn rq_r(&self) -> u8 {
        self.irq_state
    }

    /// Drives active-low Chip Select (`CS`: `0` = selected, `1` = deselected).
    /// Rising `CS` (`0 -> 1`) arms the envelope IRQ countdown timer.
    #[inline]
    pub fn cs_w<C: Upd933IrqCallback>(&mut self, state: u8, cb: &mut C) {
        let next = u8::from(state != 0);
        if self.cs == 0 && next != 0 {
            self.update_pending_irq();
        }
        self.cs = next;
        self.update_irq(cb);
    }

    /// CS framing inside a service callback, without borrowing the callback twice.
    pub fn cs_set_line(&mut self, state: u8) {
        self.cs_w(state, &mut NoopUpd933Irq);
    }

    /// Drives active-low Interrupt Disable (`ID`: `0` = disabled, `1` = enabled).
    #[inline]
    pub fn id_w<C: Upd933IrqCallback>(&mut self, state: u8, cb: &mut C) {
        self.id = u8::from(state != 0);
        self.update_irq(cb);
    }

    /// Serial byte write (`[reg, msb, lsb]`), active only while `CS == 0`.
    #[inline]
    pub fn write_byte(&mut self, data: u8) -> bool {
        if self.cs != 0 {
            return true;
        }
        if self.sound_data_pos >= 2 {
            let reg = self.sound_data[0];
            let value = (u16::from(self.sound_data[1]) << 8) | u16::from(data);
            self.sound_data_pos = 0;
            self.decode_register_write(reg, value)
        } else {
            self.sound_data[self.sound_data_pos as usize] = data;
            self.sound_data_pos += 1;
            true
        }
    }

    /// Direct 16-bit register write (bypassing 3-byte `CS` framing for embedded
    /// DSP drivers while keeping IRQ timer state synchronized if `CS != 0`).
    #[inline]
    pub fn write_reg(&mut self, reg: u8, value: u16) -> bool {
        let ok = self.decode_register_write(reg, value);
        if self.cs != 0 && matches!(reg >> 3, 0x00 | 0x02 | 0x04) {
            let mut noop = NoopUpd933Irq;
            self.update_pending_irq();
            self.update_irq(&mut noop);
        }
        ok
    }

    /// Reads the last 16-bit value written to a valid hardware register.
    #[inline]
    pub const fn read_reg_shadow(&self, reg: u8) -> u16 {
        match reg_shadow_slot(reg) {
            Some(slot) => self.reg_shadow[slot],
            None => 0,
        }
    }

    /// Reads the IRQ status byte (`0xff` if `CS != 0`), clearing the highest-
    /// priority asserted envelope IRQ flag (`DCO` > `DCW` > `DCA`).
    #[inline]
    pub fn read_byte(&mut self) -> u8 {
        if self.cs != 0 {
            0xff
        } else {
            self.irq_data(true)
        }
    }

    /// Non-destructive inspection of the next IRQ status byte.
    #[inline]
    pub fn peek_irq_data(&self) -> u8 {
        if self.cs != 0 {
            return 0xff;
        }
        let mut i = 0;
        while i < VOICE_COUNT {
            if self.dco[i].irq != 0 {
                return 4 | ((i as u8) << 3);
            }
            i += 1;
        }
        let mut i = 0;
        while i < VOICE_COUNT {
            if self.dcw[i].irq != 0 {
                return 2 | ((i as u8) << 2);
            }
            i += 1;
        }
        let mut i = 0;
        while i < VOICE_COUNT {
            if self.dca[i].irq != 0 {
                return 1 | ((i as u8) << 1);
            }
            i += 1;
        }
        0
    }

    fn irq_data(&mut self, clear: bool) -> u8 {
        let mut i = 0;
        while i < VOICE_COUNT {
            if self.dco[i].irq != 0 {
                if clear {
                    self.dco[i].irq = 0;
                }
                return 4 | ((i as u8) << 3);
            }
            i += 1;
        }
        let mut i = 0;
        while i < VOICE_COUNT {
            if self.dcw[i].irq != 0 {
                if clear {
                    self.dcw[i].irq = 0;
                }
                return 2 | ((i as u8) << 2);
            }
            i += 1;
        }
        let mut i = 0;
        while i < VOICE_COUNT {
            if self.dca[i].irq != 0 {
                if clear {
                    self.dca[i].irq = 0;
                }
                return 1 | ((i as u8) << 1);
            }
            i += 1;
        }
        0
    }

    fn update_pending_irq(&mut self) {
        self.irq_pending = 0;
        let mut env_active = false;
        let mut min_samples = u32::MAX;
        let mut i = 0;
        while i < VOICE_COUNT {
            env_active |= self.dca[i].calc_timeout(&mut min_samples);
            env_active |= self.dco[i].calc_timeout(&mut min_samples);
            env_active |= self.dcw[i].calc_timeout(&mut min_samples);
            i += 1;
        }
        if env_active {
            if min_samples == 0 {
                self.timer_active = 0;
                self.irq_timer = 0;
                self.irq_pending = 1;
            } else {
                self.timer_active = 1;
                self.irq_timer = min_samples;
            }
        } else {
            self.timer_active = 0;
            self.irq_timer = 0;
        }
    }

    #[inline]
    fn update_irq<C: Upd933IrqCallback>(&mut self, cb: &mut C) {
        let next_state = self.cs & self.id & self.irq_pending;
        if next_state != self.irq_state {
            self.irq_state = next_state;
            cb.on_irq_change(self.irq_state);
        }
    }

    fn decode_register_write(&mut self, reg: u8, value: u16) -> bool {
        if let Some(slot) = reg_shadow_slot(reg) {
            self.reg_shadow[slot] = value;
        }
        let vnum = (reg & 7) as usize;
        let mod_idx = (vnum + 6) & 7;

        match reg >> 3 {
            0x00 => {
                let dca = &mut self.dca[vnum];
                dca.direction = ((value >> 15) & 1) as u8;
                dca.rate = env_rate(((value >> 8) & 0x7f) as u8);
                dca.sustain = ((value >> 7) & 1) as u8;
                dca.target = env_target(value, DCA_TARGET_SHIFT, false);
                dca.irq = 0;
                true
            }
            0x02 => {
                let dco = &mut self.dco[vnum];
                dco.direction = ((value >> 15) & 1) as u8;
                dco.rate = env_rate(((value >> 8) & 0x7f) as u8);
                dco.sustain = ((value >> 7) & 1) as u8;
                dco.target = env_target(value, DCO_TARGET_SHIFT, true);
                dco.irq = 0;
                true
            }
            0x04 => {
                let dcw = &mut self.dcw[vnum];
                dcw.direction = ((value >> 15) & 1) as u8;
                dcw.rate = env_rate(((value >> 8) & 0x7f) as u8);
                dcw.sustain = ((value >> 7) & 1) as u8;
                dcw.target = env_target(value, DCW_TARGET_SHIFT, false);
                dcw.irq = 0;
                true
            }
            0x0c => {
                self.voices[vnum].pitch = value;
                self.update_pitch_step(vnum);
                true
            }
            0x0d => {
                let w0 = ((value >> 13) & 7) as u8;
                let w1 = if (value & (1 << 9)) != 0 {
                    ((value >> 10) & 7) as u8
                } else {
                    w0
                };
                self.voices[vnum].wave[0] = w0;
                self.voices[vnum].wave[1] = w1;
                self.voices[vnum].window = ((value >> 6) & 7) as u8;
                if (vnum & 1) == 0 {
                    self.voices[mod_idx].ring_mod = ((value >> 5) & 1) as u8;
                    self.voices[mod_idx].pitch_mod = ((value >> 3) & 3) as u8;
                    self.voices[mod_idx].mute_other = ((value >> 2) & 1) as u8;
                }
                true
            }
            0x13 => {
                self.voices[vnum].position = u32::from(value) << (PITCH_SHIFT - 4);
                true
            }
            0x17 => {
                if vnum < 4 {
                    self.voices[vnum << 1].pm_level = value as i16;
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    #[inline]
    pub fn update_pitch_step(&mut self, vnum: usize) {
        let v = &mut self.voices[vnum];
        let base_plus_dco = u32::from(v.pitch).wrapping_add(self.dco[vnum].current >> ENV_DCO_SHIFT);
        let pitch = (base_plus_dco as i32).wrapping_add(i32::from(v.pm_level));
        let mut step = 0u32;
        if pitch > 0 && pitch < (1 << 16) {
            let p = pitch as u32;
            let note = (p >> NOTE_SHIFT) as usize;
            let fine = (p & ((1 << NOTE_SHIFT) - 1)) as usize;
            step = pitch_lut(note);
            if fine != 0 {
                step = step.wrapping_add((step >> PITCH_FINE_SHIFT) * u32::from(pitch_fine_lut(fine)));
            }
        }
        v.pitch_step = step;
        let step_hi = step >> (PITCH_SHIFT - 2);
        let clamped = if step_hi > 0x400 { 0x400 } else { step_hi };
        v.dcw_limit = (0x400 - clamped) as u16;
    }

    #[inline]
    fn next_noise_pm(&mut self) -> i16 {
        // SplitMix64 deterministic PRNG (zero-state safe via golden-ratio Weyl increment)
        self.rng_state = self.rng_state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.rng_state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        ((z as u32) & (32u32 << NOTE_SHIFT)) as i16
    }

    /// Renders one native `40 kHz` sample with default internal noise generator.
    #[inline]
    pub fn tick_sample(&mut self) -> i16 {
        let mut noop = NoopUpd933Irq;
        self.tick_sample_with_irq(&mut noop)
    }

    /// Renders one native `40 kHz` sample and notifies `cb` on `RQ` transitions.
    #[inline]
    pub fn tick_sample_with_irq<C: Upd933IrqCallback>(&mut self, cb: &mut C) -> i16 {
        self.tick_sample_inner(cb, None, None)
    }

    /// Render with explicit signed offsets to each line's DCW phase-angle
    /// value. Offsets are in the native 0..1023 phase-pivot units; they alter
    /// the current sample only and do not rewrite envelope accumulators.
    /// An all-zero array is bit-identical to `tick_sample_with_irq`.
    #[inline]
    pub fn tick_sample_with_dcw_offsets<C: Upd933IrqCallback>(
        &mut self,
        cb: &mut C,
        offsets: &[i16; VOICE_COUNT],
    ) -> i16 {
        self.tick_sample_inner(cb, None, Some(offsets))
    }

    /// Renders one native `40 kHz` sample using a caller-supplied 32-bit random
    /// generator when `pitch_mod == 3` latches noise (for deterministic parity
    /// testing against external emulators).
    #[inline]
    pub fn tick_sample_with_custom_rand<C: Upd933IrqCallback>(
        &mut self,
        cb: &mut C,
        rand_fn: fn(&mut u64) -> u32,
    ) -> i16 {
        self.tick_sample_inner(cb, Some(rand_fn), None)
    }

    #[inline]
    fn tick_sample_inner<C: Upd933IrqCallback>(
        &mut self,
        cb: &mut C,
        rand_fn: Option<fn(&mut u64) -> u32>,
        dcw_offsets: Option<&[i16; VOICE_COUNT]>,
    ) -> i16 {
        let mut sum: i32 = 0;
        let mut idx = 0;
        while idx < VOICE_COUNT {
            let vnum = VOICE_MAP[idx];
            let s = self.update_voice(vnum, rand_fn, dcw_offsets.map_or(0, |offsets| offsets[vnum]));
            self.last_voices[vnum] = s;
            sum += i32::from(s);
            idx += 1;
        }
        self.sample_count = self.sample_count.wrapping_add(1);

        if self.timer_active != 0 {
            if self.irq_timer <= 1 {
                self.timer_active = 0;
                self.irq_timer = 0;
                self.irq_pending = 1;
                self.update_irq(cb);
            } else {
                self.irq_timer -= 1;
            }
        }

        if self.irq_state != 0 {
            cb.on_irq_service(self);
            if self.irq_state == 0 { cb.on_irq_change(0); }
        }

        if sum < -32_768 {
            -32_768
        } else if sum > 32_767 {
            32_767
        } else {
            sum as i16
        }
    }

    fn update_voice(&mut self, vnum: usize, rand_fn: Option<fn(&mut u64) -> u32>, dcw_offset: i16) -> i16 {
        let pos = ((self.voices[vnum].position >> PITCH_SHIFT) & 0x7ff) as u16;
        let wave_slot = ((self.voices[vnum].position >> (PITCH_SHIFT + 11)) & 1) as usize;
        let wave_id = self.voices[vnum].wave[wave_slot] & 7;
        let window_id = self.voices[vnum].window & 7;

        let raw_dcw = (self.dcw[vnum].current >> ENV_DCW_SHIFT) as u16;
        let raw_dcw = if dcw_offset == 0 { raw_dcw } else {
            (i32::from(raw_dcw) + i32::from(dcw_offset)).clamp(0, 1023) as u16
        };
        let dcw = if raw_dcw < self.voices[vnum].dcw_limit {
            raw_dcw
        } else {
            self.voices[vnum].dcw_limit
        };
        let pivot = 0x400u16.saturating_sub(dcw);
        let pos32 = u32::from(pos);
        let piv32 = u32::from(pivot);

        let phase: u16 = match wave_id {
            0 => {
                // Sawtooth: rises [0, pivot), falls [pivot, 0x800)
                if pos < pivot {
                    ((pos32 * 0x400) / piv32.max(1)) as u16
                } else {
                    (0x400 + ((pos32 - piv32) * 0x400) / (0x800 - piv32).max(1)) as u16
                }
            }
            1 => {
                // Square: rises [0, pivot) in each half-cycle, holds high, inverts second half
                let half = pos & 0x3ff;
                let mut p = if half < pivot {
                    ((u32::from(half) * 0x400) / piv32.max(1)) as u16
                } else {
                    0x3ff
                };
                p |= pos & 0x400;
                p
            }
            2 => {
                // Pulse: full cosine over [0, 2 * pivot), then held low (0x7ff)
                let width = piv32 * 2;
                if pos32 < width {
                    ((pos32 * 0x800) / width.max(1)) as u16
                } else {
                    0x7ff
                }
            }
            3 => {
                // Undocumented silent wave
                0
            }
            4 => {
                // Double sine: full cycle over [0, pivot), second full cycle over [pivot, 0x800)
                if pos < pivot {
                    ((pos32 * 0x800) / piv32.max(1)) as u16
                } else {
                    (((pos32 - piv32) * 0x800) / (0x800 - piv32).max(1)) as u16
                }
            }
            5 => {
                // Saw-pulse: rises [0, 0x400), falls [0x400, 0x400 + pivot), then held low
                if pos < 0x400 {
                    pos
                } else if pos32 < piv32 + 0x400 {
                    (0x400 + (u32::from(pos & 0x3ff) * 0x400) / piv32.max(1)) as u16
                } else {
                    0x7ff
                }
            }
            6 => {
                // Resonance: hard-synced harmonic sweep scaled by DCW
                ((pos32 + ((pos32 * u32::from(dcw)) >> 6)) & 0x7ff) as u16
            }
            _ => {
                // Wave 7 (undocumented double pulse)
                let half = pos & 0x3ff;
                if half < pivot {
                    ((u32::from(half) * 0x400) / piv32.max(1)) as u16
                } else {
                    0x7ff
                }
            }
        };

        let window: u16 = match window_id {
            0 => 0,
            1 => pos, // Sawtooth window (Reso 1)
            2 => {
                // Triangle window (Reso 2)
                let mut w = (pos & 0x3ff) * 2;
                if pos < 0x400 {
                    w ^= 0x7fe;
                }
                w
            }
            3 => {
                // Trapezoid window (Reso 3)
                if pos >= 0x400 {
                    (pos & 0x3ff) * 2
                } else {
                    0
                }
            }
            4 => {
                // Undocumented pulse window
                if pos < 0x400 {
                    pos * 2
                } else {
                    0x7ff
                }
            }
            _ => {
                // Undocumented double-saw window (5..=7)
                (0x3ff ^ (pos & 0x3ff)) * 2
            }
        };

        let mut sample = cosine_lut(phase as usize) as i16;
        if window != 0 {
            sample = ((i32::from(sample) * i32::from(0x800 - window)) / 0x800) as i16;
        }

        let vol_idx = ((self.dca[vnum].current >> ENV_DCA_SHIFT) as usize) & 0x1ff;
        let vol = volume_lut(vol_idx);
        sample = ((i32::from(sample) * i32::from(vol)) >> VOLUME_SHIFT) as i16;
        sample = sample.wrapping_sub((vol / 2) as i16);

        if self.voices[vnum].ring_mod != 0 {
            // Signed C-style truncating division `/ 0x1000` (not arithmetic shift)
            sample = ((i32::from(sample) * i32::from(self.last_sample)) / 0x1000) as i16;
        }
        if self.voices[vnum].mute_other != 0 {
            sample = sample.wrapping_sub(self.last_sample);
        }

        let old_dco = self.dco[vnum].current;
        let old_pm = self.voices[vnum].pm_level;

        self.dca[vnum].update();
        self.dcw[vnum].update();
        self.dco[vnum].update();

        if (self.sample_count & 7) == 0 {
            let pm_mode = self.voices[vnum].pitch_mod & 3;
            self.voices[vnum].pm_level = match pm_mode {
                2 => self.last_sample,
                3 => match rand_fn {
                    Some(f) => (f(&mut self.rng_state) & (32u32 << NOTE_SHIFT)) as i16,
                    None => self.next_noise_pm(),
                },
                _ => 0,
            };
        }

        if ((old_dco ^ self.dco[vnum].current) >> ENV_DCO_SHIFT) != 0
            || old_pm != self.voices[vnum].pm_level
        {
            self.update_pitch_step(vnum);
        }

        self.voices[vnum].position = self.voices[vnum]
            .position
            .wrapping_add(self.voices[vnum].pitch_step);
        self.last_sample = sample;
        sample
    }

    /// Returns true if any voice has non-zero DCA current or a rising DCA target.
    #[inline]
    pub fn is_active(&self) -> bool {
        let mut i = 0;
        while i < VOICE_COUNT {
            if self.dca[i].current != 0 || (self.dca[i].direction == 0 && self.dca[i].target != 0) {
                return true;
            }
            i += 1;
        }
        false
    }
}

// ============================================================================
// #![no_std] Pitch, Envelope Rate & DCA Level Helpers (Zero libm)
// ============================================================================

/// Fast `#![no_std]` IEEE-754 `log2(x)` accurate to `< 0.002` cents (`1.5e-6` octaves).
#[inline]
pub fn fast_log2_f32(x: f32) -> f32 {
    let bits = x.to_bits();
    let exp = ((bits >> 23) & 0xff) as i32 - 127;
    let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000);
    let u = (m - 1.0) / (m + 1.0);
    let u2 = u * u;
    let poly = u
        * (1.0
            + u2 * (0.333_333_34
                + u2 * (0.200_000_00 + u2 * (0.142_857_15 + u2 * 0.111_111_11))));
    (exp as f32) + 2.885_390_08 * poly
}

/// Fast `#![no_std]` IEEE-754 `2^x` accurate to `< 1.5e-5` relative error.
#[inline]
pub fn fast_exp2_f32(x: f32) -> f32 {
    let clamped = if x < -60.0 {
        -60.0
    } else if x > 60.0 {
        60.0
    } else {
        x
    };
    let mut i = clamped as i32;
    if clamped < 0.0 && (i as f32) != clamped {
        i -= 1;
    }
    let f = clamped - (i as f32);
    let t = f * 0.693_147_18;
    let exp_t = 1.0
        + t * (1.0
            + t * (0.5
                + t * (0.166_666_67
                    + t * (0.041_666_668 + t * (0.008_333_334 + t * 0.001_388_888_9)))));
    let pow2_i = f32::from_bits(((i + 127) as u32) << 23);
    pow2_i * exp_t
}

/// Converts frequency in Hz to the uPD933 `7.9` fixed-point semitone register
/// (`0x60..=0x67`), referenced to hardware note `62` = `442.0 Hz` at `40 kHz`.
#[inline]
pub fn hz_to_pitch_reg(hz: f32) -> u16 {
    if !(hz > 1.0 && hz < 1.0e6) {
        return 1;
    }
    // log2(442.0) = 8.78790256
    let semitones = 62.0 + 12.0 * (fast_log2_f32(hz) - 8.787_902_56);
    let scaled = semitones * 512.0 + 0.5;
    if scaled <= 1.0 {
        1
    } else if scaled >= 65_535.0 {
        65_535
    } else {
        scaled as u16
    }
}

/// Maps a linear amplitude `gain` in `[0.0, 1.0]` onto the uPD933's 7-bit
/// logarithmic `DCA` register scale (`0..=127`, spanning `~78 dB`).
#[inline]
pub fn linear_to_dca_level(gain: f32) -> u8 {
    if !(gain > 0.000_13) {
        return 0;
    }
    if gain >= 1.0 {
        return 127;
    }
    // VOLUME_LUT[4 * L] / VOLUME_LUT[508] = 2^(52 * (L - 127) / 511)
    let level = 127.0 + (511.0 / 52.0) * fast_log2_f32(gain) + 0.5;
    if level <= 1.0 {
        1
    } else if level >= 127.0 {
        127
    } else {
        level as u8
    }
}

/// Binary-searches the monotonic 7-bit uPD933 rate table (`0..=127`) for the
/// hardware rate closest to `wanted_step_per_sample`.
#[inline]
pub fn rate_code_for_step(wanted: u32) -> u8 {
    if wanted >= 491_520 {
        return 127;
    }
    if wanted <= 8 {
        return 0;
    }
    let mut lo: u8 = 0;
    let mut hi: u8 = 127;
    while lo + 1 < hi {
        let mid = (lo + hi) >> 1;
        if env_rate(mid) <= wanted {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let diff_lo = wanted.saturating_sub(env_rate(lo));
    let diff_hi = env_rate(hi).saturating_sub(wanted);
    if diff_hi < diff_lo {
        hi
    } else {
        lo
    }
}


/// Binary-searches the monotonic 7-bit uPD933 rate table (`0..=127`) for the
/// hardware rate closest to `delta / (seconds * 40_000.0)`.
#[inline]
pub fn rate_code_for_delta(delta: u32, seconds: f32) -> u8 {
    if delta == 0 {
        return 127;
    }
    let secs = if seconds > 0.000_5 { seconds } else { 0.000_5 };
    let samples = secs * (CHIP_SAMPLE_RATE_HZ as f32);
    let wanted_f = (delta as f32) / samples;
    let wanted = if wanted_f >= 491_520.0 {
        return 127;
    } else if wanted_f <= 8.0 {
        return 0;
    } else {
        (wanted_f + 0.5) as u32
    };

    let mut lo: u8 = 0;
    let mut hi: u8 = 127;
    while lo + 1 < hi {
        let mid = (lo + hi) >> 1;
        if env_rate(mid) <= wanted {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let diff_lo = wanted.saturating_sub(env_rate(lo));
    let diff_hi = env_rate(hi).saturating_sub(wanted);
    if diff_hi < diff_lo {
        hi
    } else {
        lo
    }
}

// ============================================================================
// Polyphase 40 kHz -> Host Resampler & Leviathan CZPD Chip-Mode Voice
// ============================================================================

/// Allocation-free 16-tap polyphase Blackman sinc resampler bridging the
/// uPD933's native `40 kHz` output bus to arbitrary host sample rates.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CzSincResampler {
    ring: [i16; SINC_TAPS],
    write_pos: u8,
    primed: u8,
    phase_q24: u32,
}

impl Default for CzSincResampler {
    #[inline]
    fn default() -> Self {
        Self::NEW
    }
}

impl CzSincResampler {
    pub const NEW: Self = Self {
        ring: [0; SINC_TAPS],
        write_pos: 0,
        primed: 0,
        phase_q24: 0,
    };

    #[inline]
    pub fn reset(&mut self) {
        *self = Self::NEW;
    }

    #[inline]
    pub(crate) fn history_empty(&self) -> bool {
        self.ring.iter().all(|&sample| sample == 0)
    }

    #[inline]
    fn push_chip_sample(&mut self, sample: i16) {
        let idx = (self.write_pos as usize) & (SINC_TAPS - 1);
        self.ring[idx] = sample;
        self.write_pos = ((idx + 1) & (SINC_TAPS - 1)) as u8;
    }

    #[inline]
    pub fn step<F: FnMut() -> i16>(&mut self, host_rate: f32, mut next_chip_sample: F) -> f32 {
        self.step_with_scale(host_rate, 1.0, &mut next_chip_sample)
    }

    /// Reconstruct a native chip bus with an explicit output scale before the
    /// final clamp. Shared eight-line hosts use headroom here, avoiding integer
    /// predivision or single-line normalization clipping their polyphonic sum.
    /// Scale 1 preserves the existing single-note renderer exactly.
    #[inline]
    pub fn step_with_scale<F: FnMut() -> i16>(
        &mut self,
        host_rate: f32,
        output_scale: f32,
        mut next_chip_sample: F,
    ) -> f32 {
        let safe_host = if host_rate >= 8_000.0 && host_rate <= 384_000.0 {
            host_rate
        } else {
            48_000.0
        };
        if self.primed == 0 {
            let mut k = 0;
            while k < SINC_TAPS / 2 {
                let s = next_chip_sample();
                self.push_chip_sample(s);
                k += 1;
            }
            self.primed = 1;
        }

        let ratio_q24 = (((CHIP_SAMPLE_RATE_HZ as f32) / safe_host) * 16_777_216.0 + 0.5) as u32;
        let phase_idx = ((self.phase_q24 >> 18) as usize) & (SINC_PHASES - 1);
        let coeffs = sinc_phase_row(phase_idx, safe_host);

        // Convolve oldest -> newest across the 16-sample circular history
        let base = self.write_pos as usize;
        let mut acc: i32 = 0;
        let mut t = 0;
        while t < SINC_TAPS {
            let s = self.ring[(base + t) & (SINC_TAPS - 1)] as i32;
            acc += s * (coeffs[t] as i32);
            t += 1;
        }

        let total_q24 = u64::from(self.phase_q24) + u64::from(ratio_q24);
        let advance = (total_q24 >> 24) as usize;
        self.phase_q24 = (total_q24 & 0x00ff_ffff) as u32;

        let mut i = 0;
        while i < advance {
            let s = next_chip_sample();
            self.push_chip_sample(s);
            i += 1;
        }

        // Single full-scale uPD933 voice at DCA=127 swings +-3888; Q14 sum = 16384.
        // Scale by 0.90 / (3888 * 16384) to leave headroom for Gibbs sinc peaks.
        let norm = (acc as f32) * (0.90 / (3_888.0 * 16_384.0));
        let norm = if output_scale == 1.0 { norm } else {
            norm * if output_scale.is_finite() { output_scale.clamp(0.0, 1.0) } else { 0.0 }
        };
        if norm < -1.0 {
            -1.0
        } else if norm > 1.0 {
            1.0
        } else {
            norm
        }
    }
}

/// Maps Leviathan's 8 `CZPD` waveform indices (`0..8`) onto hardware uPD933
/// `(wave_id, window_id)` pairs:
/// `Saw, Square, Pulse, DoubleSine, SawPulse, Reso1, Reso2, Reso3`.
#[inline]
pub const fn czpd_wave_and_window(index: usize) -> (u8, u8) {
    match index & 7 {
        0 => (0, 0), // Sawtooth
        1 => (1, 0), // Square
        2 => (2, 0), // Pulse
        3 => (4, 0), // Double Sine
        4 => (5, 0), // Saw-Pulse
        5 => (6, 1), // Reso 1: Resonance + Sawtooth window
        6 => (6, 2), // Reso 2: Resonance + Triangle window
        _ => (6, 3), // Reso 3: Resonance + Trapezoid window
    }
}

#[inline]
fn param_choice_8(x: f32) -> usize {
    let clamped = if x <= 0.0 {
        0.0
    } else if x >= 1.0 {
        1.0
    } else {
        x
    };
    let idx = (clamped * 8.0) as usize;
    if idx >= 8 { 7 } else { idx }
}

#[inline]
fn clamp01(x: f32) -> f32 {
    if x <= 0.0 {
        0.0
    } else if x >= 1.0 {
        1.0
    } else {
        x
    }
}

#[inline]
fn abs_f32(x: f32) -> f32 {
    if x < 0.0 { -x } else { x }
}

/// Authentic integer uPD933 voice driver for Leviathan's `CZPD` (`MachineKind::CzPhaseDist`).
///
/// Uses three hardware uPD933 voice pairs simultaneously on one dedicated chip:
/// - Pair `(5, 0)`: Clean `Line 1` + `Line 2'` dual oscillator mix.
/// - Pair `(7, 2)`: Hardware 12-bit integer Ring Modulator (`ring_mod = 1`,
///   `mute_other = 1` canceling dry `voice 7` on the chip's summer bus).
/// - Pair `(1, 4)`: Hardware 8-sample `+32`-semitone Noise Pitch Modulator +
///   Ring Modulator (`pitch_mod = 3`, `ring_mod = 1`, `mute_other = 1`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CzChipVoice {
    pub chip: Upd933Core,
    resampler: CzSincResampler,
    velocity: f32,
    last_targets: [u8; 6],
    gate_open: u8,
    active_latch: u8,
}

const _: () = assert!(core::mem::size_of::<CzChipVoice>() <= 768);

impl Default for CzChipVoice {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl CzChipVoice {
    pub const fn new() -> Self {
        Self {
            chip: Upd933Core::new(MASTER_CLOCK_HZ),
            resampler: CzSincResampler::NEW,
            velocity: 0.0,
            last_targets: [0; 6],
            gate_open: 0,
            active_latch: 0,
        }
    }

    pub fn reset(&mut self) {
        self.chip.reset();
        self.resampler.reset();
        self.velocity = 0.0;
        self.last_targets = [0; 6];
        self.gate_open = 0;
        self.active_latch = 0;
    }

    // Avoid re-decoding static configuration and scanning IRQ envelopes on
    // every host sample. Envelope/phase writes must not use this helper.
    #[inline]
    fn write_config(&mut self, reg: u8, value: u16) {
        if self.chip.read_reg_shadow(reg) != value {
            self.chip.write_reg(reg, value);
        }
    }

    #[inline]
    fn write_dca_step(&mut self, vnum: usize, level: u8, seconds: f32) {
        let target = env_target(u16::from(level), DCA_TARGET_SHIFT, false);
        let cur = self.chip.dca[vnum].current;
        let down = cur > target;
        let delta = if down { cur - target } else { target - cur };
        let rate = rate_code_for_delta(delta, seconds);
        let word = (if down { 0x8000 } else { 0 })
            | (u16::from(rate) << 8)
            | 0x0080
            | u16::from(level & 0x7f);
        self.chip.write_reg(vnum as u8, word);
    }

    #[inline]
    fn write_dcw_trigger(&mut self, vnum: usize, depth: f32, decay_seconds: f32) {
        let d = clamp01(depth);
        let peak_lvl = (d * 127.0 + 0.5) as u8;
        let floor_lvl = (d * 0.20 * 127.0 + 0.5) as u8;
        let peak_cur = env_target(u16::from(peak_lvl), DCW_TARGET_SHIFT, false);
        let floor_target = env_target(u16::from(floor_lvl), DCW_TARGET_SHIFT, false);
        self.chip.dcw[vnum].current = peak_cur;
        let delta = peak_cur.saturating_sub(floor_target);
        // Scale 1-pole tau by 2.0 so linear hardware ramp matches perceptual decay time
        let rate = rate_code_for_delta(delta, decay_seconds * 2.0);
        let word = 0x8000 | (u16::from(rate) << 8) | 0x0080 | u16::from(floor_lvl & 0x7f);
        self.chip.write_reg(0x20 + (vnum as u8), word);
    }

    #[inline]
    pub fn step(
        &mut self,
        base_hz: f32,
        sample_rate: f32,
        gate: bool,
        trigger: Option<f32>,
        params: &[f32; 8],
        rng: &mut u32,
        calibrated: bool,
    ) -> f32 {
        let [wave_a, wave_b_mix, depth, dcw_decay, amp_attack, amp_release, mod_mode, detune] =
            *params;

        let attack_s = 0.001 + 0.15 * amp_attack * amp_attack;
        let release_s = 0.006 + 1.5 * amp_release * amp_release;
        let dcw_decay_s = 0.012 + 1.2 * dcw_decay * dcw_decay;

        if let Some(vel) = trigger {
            let v = clamp01(vel);
            let was_silent = !self.chip.is_active();
            self.velocity = v;
            // Seed chip noise generator deterministically from lane rng on fresh notes
            if was_silent {
                *rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                self.chip
                    .set_seed(0x0000_0933_0000_0000 | u64::from(*rng));
                let active_voices = [5usize, 0, 7, 2, 1, 4];
                let mut k = 0;
                while k < active_voices.len() {
                    self.chip.write_reg(0x98 + (active_voices[k] as u8), 0);
                    k += 1;
                }
            }
            let active_voices = [5usize, 0, 7, 2, 1, 4];
            let mut k = 0;
            while k < active_voices.len() {
                self.write_dcw_trigger(active_voices[k], depth, dcw_decay_s);
                k += 1;
            }
            self.active_latch = 1;
        }

        if self.active_latch == 0 && !gate {
            return 0.0;
        }

        // Compute Line 1 / Line 2' waveforms & pitches
        let (hw_wave_a, hw_win_a) = czpd_wave_and_window(param_choice_8(wave_a));
        let b_scan = if 2.0 * wave_b_mix - 1.0 > 0.0 {
            2.0 * wave_b_mix - 1.0
        } else {
            0.0
        };
        let (hw_wave_b, hw_win_b) = czpd_wave_and_window(param_choice_8(b_scan));
        let blend = if wave_b_mix < 0.5 { wave_b_mix } else { 0.5 };

        let d = clamp01(detune) * 2.0 - 1.0;
        let (hz_a, hz_b) = if calibrated {
            let spread = 1.0 + 0.03 * abs_f32(d);
            if d >= 0.0 {
                (base_hz / spread, base_hz * spread)
            } else {
                (base_hz * spread, base_hz / spread)
            }
        } else {
            (base_hz, base_hz * (1.0 + 0.06 * d))
        };

        let pitch_a = hz_to_pitch_reg(hz_a);
        let pitch_b = hz_to_pitch_reg(hz_b);

        // Configure pitch & waveform registers across the 3 hardware pairs:
        // Pair 0: (5, 0) dry Line 1 + Line 2'
        // Pair 1: (7, 2) hardware ring mod (mod bits on reg 0x6c -> voice 2)
        // Pair 2: (1, 4) hardware noise pitch mod + ring (mod bits on reg 0x6e -> voice 4)
        let odd_voices = [5usize, 7, 1];
        let even_voices = [0usize, 2, 4];
        let mut p = 0;
        while p < 3 {
            let vo = odd_voices[p];
            let ve = even_voices[p];
            if self.chip.voices[vo].pitch != pitch_a {
                self.chip.write_reg(0x60 + (vo as u8), pitch_a);
            }
            if self.chip.voices[ve].pitch != pitch_b {
                self.chip.write_reg(0x60 + (ve as u8), pitch_b);
            }
            p += 1;
        }

        let wave_word_a = (u16::from(hw_wave_a) << 13) | (u16::from(hw_win_a) << 6);
        let wave_word_b = (u16::from(hw_wave_b) << 13) | (u16::from(hw_win_b) << 6);

        // Even registers 0x68..0x6f carry mod bits for `(vnum + 6) & 7`:
        // - reg 0x6a (vnum 2 -> mod voice 0): mod = 0 (clean)
        // - reg 0x6c (vnum 4 -> mod voice 2): ring_mod=1 (1<<5), mute_other=1 (1<<2) => 0x0024
        // - reg 0x6e (vnum 6 -> mod voice 4): ring_mod=1 (1<<5), pitch_mod=3 (3<<3), mute_other=1 (1<<2) => 0x003c
        // - reg 0x68 (vnum 0 -> mod voice 6): mod = 0
        self.write_config(0x6d, wave_word_a); // voice 5
        self.write_config(0x6f, wave_word_a); // voice 7
        self.write_config(0x69, wave_word_a); // voice 1

        self.write_config(0x68, wave_word_b); // voice 0 (mod_voice 6 = 0)
        self.write_config(0x6a, wave_word_b); // voice 2 (mod_voice 0 = clean)
        self.write_config(0x6c, wave_word_b | 0x0024); // voice 4 (mod_voice 2 = ring + mute_other)
        self.write_config(0x6e, 0x003c); // voice 6 unused (mod_voice 4 = ring + noise_pm + mute_other)

        // Compute continuous dry / ring / noise pair weights
        let m = clamp01(mod_mode);
        let (dry_w, ring_w, noise_w) = if m <= 0.5 {
            let r = 2.0 * m;
            (1.0 - r, r, 0.0)
        } else {
            let n = 2.0 * m - 1.0;
            (0.0, 1.0 - n, n)
        };

        let target_levels: [u8; 6] = if gate {
            let v = self.velocity;
            let dry_a = linear_to_dca_level(v * dry_w * (1.0 - blend));
            let dry_b = linear_to_dca_level(v * dry_w * blend);
            let ring_lvl = linear_to_dca_level(v * ring_w);
            let noise_lvl = linear_to_dca_level(v * noise_w);
            [
                dry_a,                                   // voice 5 (Line 1 dry)
                dry_b,                                   // voice 0 (Line 2' dry)
                if ring_lvl > 0 || self.chip.dca[2].current != 0 { 127 } else { 0 },      // voice 7 (Ring carrier, canceled on bus by mute_other)
                ring_lvl,                                // voice 2 (Ring output)
                if noise_lvl > 0 || self.chip.dca[4].current != 0 { 127 } else { 0 },     // voice 1 (Noise-ring carrier, canceled on bus)
                noise_lvl,                               // voice 4 (Noise-ring output)
            ]
        } else {
            // Keep odd carrier at 127 while its muted even partner rings out; once the
            // even partner reaches 0, drop the odd carrier immediately to 0.
            let ring_active = self.chip.dca[2].current != 0;
            let noise_active = self.chip.dca[4].current != 0;
            [
                0,
                0,
                if ring_active { 127 } else { 0 },
                0,
                if noise_active { 127 } else { 0 },
                0,
            ]
        };

        let mapped_voices = [5usize, 0, 7, 2, 1, 4];
        let gate_u8 = u8::from(gate);
        let need_env_refresh = trigger.is_some()
            || self.gate_open != gate_u8
            || self.last_targets != target_levels;

        if need_env_refresh {
            let env_s = if gate { attack_s } else { release_s };
            // Carriers 7 and 1 snap immediately because their dry signal cancels via `mute_other`
            if self.last_targets[2] != target_levels[2] || trigger.is_some() {
                self.chip.dca[7].current =
                    env_target(u16::from(target_levels[2]), DCA_TARGET_SHIFT, false);
                self.chip.dca[7].target = self.chip.dca[7].current;
                self.chip.dca[7].sustain = 1;
            }
            if self.last_targets[4] != target_levels[4] || trigger.is_some() {
                self.chip.dca[1].current =
                    env_target(u16::from(target_levels[4]), DCA_TARGET_SHIFT, false);
                self.chip.dca[1].target = self.chip.dca[1].current;
                self.chip.dca[1].sustain = 1;
            }
            for idx in [0usize, 1, 3, 5] {
                let vnum = mapped_voices[idx];
                if trigger.is_some() || self.gate_open != gate_u8 || self.last_targets[idx] != target_levels[idx] {
                    self.write_dca_step(vnum, target_levels[idx], env_s);
                }
            }
            self.last_targets = target_levels;
            self.gate_open = gate_u8;
        }

        // Check if all audible envelopes have completely decayed to silence
        let audible_active = self.chip.dca[5].current != 0
            || self.chip.dca[0].current != 0
            || self.chip.dca[2].current != 0
            || self.chip.dca[4].current != 0
            || gate;
        if !audible_active {
            self.chip.dca[7].current = 0;
            self.chip.dca[7].target = 0;
            self.chip.dca[1].current = 0;
            self.chip.dca[1].target = 0;
            // Drain the finite reconstruction history rather than cut off
            // the last samples of a release. No new chip samples are audible.
            if self.resampler.ring.iter().all(|&sample| sample == 0) {
                self.resampler.reset();
                self.active_latch = 0;
                return 0.0;
            }
        }

        let chip_ref = &mut self.chip;
        let out = self.resampler.step(sample_rate, || chip_ref.tick_sample());
        let gain = if calibrated { 0.76 } else { 1.0 };
        out * gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_dcw_offsets_are_sample_and_state_identical_to_legacy_core() {
        let mut legacy = Upd933Core::default();
        for (index, &(odd, even)) in LINE_PAIRS.iter().enumerate() {
            for voice in [odd, even] {
                legacy.write_reg(0x60 + voice as u8, hz_to_pitch_reg(110.0 + index as f32 * 97.0));
                legacy.write_reg(voice as u8, 0x7f80 | (80 + index as u16 * 8));
                legacy.write_reg(0x20 + voice as u8, 0x7f80 | (55 + index as u16 * 11));
                legacy.write_reg(0x68 + voice as u8, ((index as u16 + 1) << 13) | 0x003c);
            }
        }
        let mut zero_offset = legacy;
        for _ in 0..4096 {
            assert_eq!(legacy.tick_sample(), zero_offset.tick_sample_with_dcw_offsets(&mut NoopUpd933Irq, &[0; VOICE_COUNT]));
            assert_eq!(legacy.voices, zero_offset.voices);
            assert_eq!(legacy.dca, zero_offset.dca);
            assert_eq!(legacy.dcw, zero_offset.dcw);
            assert_eq!(legacy.dco, zero_offset.dco);
            assert_eq!(legacy.last_voices, zero_offset.last_voices);
            assert_eq!(legacy.rng_state, zero_offset.rng_state);
            assert_eq!(legacy.irq_timer, zero_offset.irq_timer);
        }
    }

    #[test]
    fn sinc_optional_scale_preserves_legacy_and_applies_headroom_before_clamp() {
        for rate in [8_000.0, 40_000.0, 48_000.0, 384_000.0] {
            let mut legacy = CzSincResampler::NEW;
            let mut explicit = legacy;
            let mut n = 0i16;
            let mut m = 0i16;
            for _ in 0..256 {
                let a = legacy.step(rate, || { n = n.wrapping_add(631); n });
                let b = explicit.step_with_scale(rate, 1.0, || { m = m.wrapping_add(631); m });
                assert_eq!(a.to_bits(), b.to_bits());
                assert_eq!(n, m);
            }
        }
        let mut sum = CzSincResampler::NEW;
        let mut full = 0.0;
        for _ in 0..64 { full = sum.step_with_scale(40_000.0, 0.125, || 31_104); }
        assert!((full - 0.9).abs() < 0.000_001, "full bus was clipped before scaling: {full}");
    }

    #[test]
    fn live_dcw_offsets_change_sound_without_rewriting_envelope_state() {
        let mut base = Upd933Core::default();
        base.write_reg(0x65, hz_to_pitch_reg(330.0));
        base.write_reg(0x6d, 0);
        base.write_reg(5, 0x7f80 | 99);
        base.write_reg(0x25, 0x7f80 | 30);
        let mut shifted = base;
        let mut changed = 0;
        for _ in 0..2048 {
            let dry = base.tick_sample();
            let wet = shifted.tick_sample_with_dcw_offsets(&mut NoopUpd933Irq, &[350; VOICE_COUNT]);
            changed += usize::from(dry != wet);
            assert_eq!(base.dca, shifted.dca);
            assert_eq!(base.dcw, shifted.dcw);
            assert_eq!(base.dco, shifted.dco);
            assert_eq!(base.reg_shadow, shifted.reg_shadow);
        }
        assert!(changed > 1024, "DCW offset did not reach the waveform generator");
    }

    struct TestIrqSink {
        edges: usize,
        last: u8,
    }

    impl Upd933IrqCallback for TestIrqSink {
        fn on_irq_change(&mut self, state: u8) {
            self.edges += 1;
            self.last = state;
        }
    }

    #[test]
    fn irq_decoder_all_sources_and_zero_delta_timing() {
        for v in 0..VOICE_COUNT {
            assert_eq!(decode_irq_status(1 | ((v as u8) << 1)), Some((Upd933IrqEnv::Dca,v)));
            assert_eq!(decode_irq_status(2 | ((v as u8) << 2)), Some((Upd933IrqEnv::Dcw,v)));
            assert_eq!(decode_irq_status(4 | ((v as u8) << 3)), Some((Upd933IrqEnv::Dco,v)));
        }
        assert_eq!(decode_irq_status(0),None);
        assert_eq!(decode_irq_status(0xff),None);
        let mut chip=Upd933Core::default();
        chip.write_reg(0,0x7f00);
        assert_eq!(chip.rq_r(),0);
        chip.tick_sample();
        assert_eq!(chip.rq_r(),1);
        chip.cs_set_line(0);
        assert_eq!(chip.read_byte(),1);
    }

    #[test]
    fn lut_endpoints_and_monotonicity_match_hardware_invariants() {
        assert_eq!(cosine_lut(0), 0);
        assert_eq!(cosine_lut(0x7ff), 0);
        // Divisor is odd (0x7ff = 2047), so indices 0x3ff and 0x400 straddle pi at 4094.997 -> 4094
        assert_eq!(cosine_lut(0x3ff), 4094);
        assert_eq!(cosine_lut(0x400), 4094);
        assert_eq!(volume_lut(0), 0);
        assert_eq!(volume_lut(0x1ff), 8192);
        for i in 1..0x80 {
            assert!(pitch_lut(i) > pitch_lut(i - 1));
        }
        for i in 1..0x200 {
            assert!(pitch_fine_lut(i) >= pitch_fine_lut(i - 1));
            assert!(volume_lut(i) >= volume_lut(i - 1));
        }
    }

    #[test]
    fn serial_cs_framing_and_envelope_irq_priority_work_accurately() {
        let mut chip = Upd933Core::default();
        let mut sink = TestIrqSink { edges: 0, last: 0 };

        // CS high ignores writes and returns 0xff on read
        chip.write_byte(0x00);
        assert_eq!(chip.read_byte(), 0xff);

        // Write fast non-sustaining DCA, DCW, and DCO steps on voices 3, 2, 1
        chip.cs_w(0, &mut sink);
        // Voice 3 DCA: dir=0, rate=127 (491520/sample), sustain=0, level=1 (target = 1<<18 = 262144 -> 1 sample)
        for b in [0x03u8, 0x7f, 0x01] {
            chip.write_byte(b);
        }
        // Voice 2 DCW: dir=0, rate=127, sustain=0, level=1 (target = 1<<19 = 524288 -> 2 samples)
        for b in [0x22u8, 0x7f, 0x01] {
            chip.write_byte(b);
        }
        // Voice 1 DCO: dir=0, rate=127, sustain=0, level=1 (target = 1<<16 = 65536 -> 1 sample)
        for b in [0x11u8, 0x7f, 0x01] {
            chip.write_byte(b);
        }
        chip.cs_w(1, &mut sink);
        assert_eq!(chip.rq_r(), 0);

        // Tick 1 sample: Voice 1 DCO and Voice 3 DCA reach target and assert RQ!
        chip.tick_sample_with_irq(&mut sink);
        assert_eq!(chip.rq_r(), 1);
        assert_eq!(sink.last, 1);

        // Tick 2nd sample so Voice 2 DCW also latches IRQ
        chip.tick_sample_with_irq(&mut sink);

        // Read back under CS=0: priority must be DCO (4 | (1<<3) = 12), then DCW (2 | (2<<2) = 10), then DCA (1 | (3<<1) = 7), then 0!
        chip.cs_w(0, &mut sink);
        assert_eq!(chip.rq_r(), 0);
        assert_eq!(chip.read_byte(), 4 | (1 << 3));
        assert_eq!(chip.read_byte(), 2 | (2 << 2));
        assert_eq!(chip.read_byte(), 1 | (3 << 1));
        assert_eq!(chip.read_byte(), 0);
        chip.cs_w(1, &mut sink);
        assert_eq!(chip.rq_r(), 0);
    }

    #[test]
    fn cz_chip_voice_remains_bounded_across_all_waves_rates_and_notes() {
        for sample_rate in [8_000.0_f32, 40_000.0, 48_000.0, 96_000.0] {
            for wave in 0..8 {
                let params = [
                    (wave as f32 + 0.5) / 8.0,
                    0.5 + 0.5 * ((wave as f32 + 0.5) / 8.0),
                    1.0,
                    0.25,
                    0.02,
                    0.20,
                    if wave % 2 == 0 { 0.5 } else { 1.0 },
                    0.55,
                ];
                for note in [24, 48, 60, 69, 84, 108] {
                    // 261.62558 * 2^semitones
                    let exp = exp2_rat_q62(note as i128 - 60, 12);
                    let hz = 261.625_58_f32 * ((exp as f32) / (Q62_ONE as f32));
                    let mut voice = CzChipVoice::new();
                    let mut rng = 0x1234_5678u32;
                    let mut peak = 0.0_f32;
                    for i in 0..256 {
                        let gate = i < 180;
                        let trig = if i == 0 || i == 96 { Some(1.0) } else { None };
                        let s = voice.step(hz, sample_rate, gate, trig, &params, &mut rng, false);
                        assert!((-1.001..=1.001).contains(&s), "unbounded sample {s}");
                        let mag = abs_f32(s);
                        if mag > peak {
                            peak = mag;
                        }
                    }
                    assert!(peak > 0.02, "silent wave {wave} note {note} rate {sample_rate}");
                }
            }
        }
    }

    #[test]
    fn reconstruction_banks_have_unity_dc_and_attenuate_high_frequency() {
        for rate in [8_000.0, 16_000.0, 32_000.0, 40_000.0, 48_000.0] {
            for phase in 0..SINC_PHASES {
                let row = sinc_phase_row(phase, rate);
                assert_eq!(row.iter().map(|&v| i32::from(v)).sum::<i32>(), 16_384);
            }
        }
        let alternating = |rate| {
            sinc_phase_row(0, rate).iter().enumerate()
                .map(|(i, &v)| if i % 2 == 0 { i32::from(v) } else { -i32::from(v) })
                .sum::<i32>().abs()
        };
        assert!(alternating(8_000.0) < alternating(40_000.0));
    }

    #[test]
    fn ring_carrier_survives_crossfade_until_partner_is_silent() {
        let mut voice = CzChipVoice::new();
        let mut rng = 77;
        let mut params = [0.0, 0.5, 0.8, 0.1, 0.1, 0.2, 0.5, 0.5];
        for i in 0..1024 {
            voice.step(220.0, 48_000.0, true, (i == 0).then_some(1.0), &params, &mut rng, false);
        }
        params[6] = 0.0;
        voice.step(220.0, 48_000.0, true, None, &params, &mut rng, false);
        assert!(voice.chip.dca[2].current > 0);
        assert_eq!(voice.chip.dca[7].current, env_target(127, DCA_TARGET_SHIFT, false));
        for _ in 0..8192 {
            voice.step(220.0, 48_000.0, true, None, &params, &mut rng, false);
        }
        assert_eq!(voice.chip.dca[2].current, 0);
        assert_eq!(voice.chip.dca[7].current, 0);
    }

    #[test]
    fn calibrated_detune_is_symmetric_and_centers_identically() {
        let mut center = CzChipVoice::new();
        let mut down = CzChipVoice::new();
        let mut up = CzChipVoice::new();
        let base = [0.06, 0.50, 0.72, 0.34, 0.08, 0.28, 0.0, 0.50];
        let mut down_p = base;
        down_p[7] = 0.25;
        let mut up_p = base;
        up_p[7] = 0.75;
        let mut rng = 77u32;
        for i in 0..128 {
            let trig = if i == 0 { Some(0.85) } else { None };
            center.step(220.0, 48_000.0, true, trig, &base, &mut rng, true);
            down.step(220.0, 48_000.0, true, trig, &down_p, &mut rng, true);
            up.step(220.0, 48_000.0, true, trig, &up_p, &mut rng, true);
        }
        assert_eq!(center.chip.voices[5].pitch, center.chip.voices[0].pitch);
        assert_eq!(down.chip.voices[5].pitch, up.chip.voices[0].pitch);
        assert_eq!(down.chip.voices[0].pitch, up.chip.voices[5].pitch);
    }

    #[test]
    fn env_rate_is_non_decreasing_and_zero_is_minimum() {
        assert_eq!(env_rate(0), 8);
        assert!(env_rate(0x7f) > env_rate(0));
        for r in 1..=0x7f_u8 {
            assert!(env_rate(r) >= env_rate(r - 1));
        }
        assert_eq!(env_rate(0xff), env_rate(0x7f)); // masked to 7 bits
    }

    #[test]
    fn env_target_masks_and_pitch_shift_are_applied() {
        assert_eq!(env_target(0xff, 16, false), 0x7f_u32 << 16);
        assert_eq!(env_target(0xff, 16, true), (0x3f_u32 << 16) << DCO_UNIT_SHIFT);
        assert_eq!(env_target(0x40, 0, true), 0);
        assert_eq!(env_target(0x40, 0, false), 0x40_u32);
    }

    #[test]
    fn hz_to_pitch_reg_is_safe_for_out_of_range_frequencies() {
        assert_eq!(hz_to_pitch_reg(0.0), 1);
        assert_eq!(hz_to_pitch_reg(-10.0), 1);
        assert_eq!(hz_to_pitch_reg(f32::NAN), 1);
        assert_eq!(hz_to_pitch_reg(1.0e6), 1);
        let reg = hz_to_pitch_reg(442.0);
        assert!(reg >= 1);
    }

    #[test]
    fn linear_to_dca_level_clamps_extremes_and_is_monotonic() {
        assert_eq!(linear_to_dca_level(0.0), 0);
        assert_eq!(linear_to_dca_level(-1.0), 0);
        assert_eq!(linear_to_dca_level(f32::NAN), 0);
        assert_eq!(linear_to_dca_level(1.0), 127);
        assert_eq!(linear_to_dca_level(2.5), 127);
        let mut prev = 0u8;
        for i in 1..=100 {
            let gain = i as f32 / 100.0;
            let lvl = linear_to_dca_level(gain);
            assert!(lvl >= 1 && lvl <= 127);
            assert!(lvl >= prev);
            prev = lvl;
        }
    }

    #[test]
    fn czpd_wave_and_window_cycles_mod_8_and_matches_known_entries() {
        for i in 0..8 {
            assert_eq!(czpd_wave_and_window(i), czpd_wave_and_window(i + 8));
        }
        assert_eq!(czpd_wave_and_window(0), (0, 0));
        assert_eq!(czpd_wave_and_window(5), (6, 1));
        assert_eq!(czpd_wave_and_window(6), (6, 2));
        assert_eq!(czpd_wave_and_window(7), (6, 3));
    }

    #[test]
    fn voice_step_is_finite_and_deterministic_for_same_inputs() {
        let params = [0.06, 0.50, 0.72, 0.34, 0.08, 0.28, 0.0, 0.50];
        let mut a = CzChipVoice::new();
        let mut b = CzChipVoice::new();
        let mut rng_a = 1234u32;
        let mut rng_b = 1234u32;
        for i in 0..256 {
            let trig = (i == 0).then_some(0.9);
            let out_a = a.step(220.0, 48_000.0, true, trig, &params, &mut rng_a, false);
            let out_b = b.step(220.0, 48_000.0, true, trig, &params, &mut rng_b, false);
            assert!(out_a.is_finite());
            assert_eq!(out_a, out_b);
        }
    }

    #[test]
    fn voice_reset_restores_initial_behaviour() {
        let params = [0.06, 0.50, 0.72, 0.34, 0.08, 0.28, 0.0, 0.50];
        let mut reset_voice = CzChipVoice::new();
        let mut fresh = CzChipVoice::new();
        let mut rng_r = 55u32;
        let mut rng_f = 55u32;
        for i in 0..64 {
            let trig = (i == 0).then_some(0.9);
            reset_voice.step(220.0, 48_000.0, true, trig, &params, &mut rng_r, false);
        }
        reset_voice.reset();
        rng_r = 55u32;
        for i in 0..128 {
            let trig = (i == 0).then_some(0.9);
            let out_r = reset_voice.step(220.0, 48_000.0, true, trig, &params, &mut rng_r, false);
            let out_f = fresh.step(220.0, 48_000.0, true, trig, &params, &mut rng_f, false);
            assert_eq!(out_r, out_f);
        }
    }
}
