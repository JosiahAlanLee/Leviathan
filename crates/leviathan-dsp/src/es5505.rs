// The ES5505 chip core is adapted from MAME's src/devices/sound/es5506.cpp
// and src/devices/sound/es5506.h.
//
// BSD 3-Clause License
// Copyright (c) Aaron Giles
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are met:
//
// 1. Redistributions of source code must retain the above copyright notice, this
//    list of conditions and the following disclaimer.
//
// 2. Redistributions in binary form must reproduce the above copyright notice,
//    this list of conditions and the following disclaimer in the documentation
//    and/or other materials provided with the distribution.
//
// 3. Neither the name of the copyright holder nor the names of its
//    contributors may be used to endorse or promote products derived from
//    this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
// AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
// IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
// DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
// FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
// DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
// SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
// CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
// OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! Register-level Ensoniq ES5505 ("OTIS") core and dynamic ACT resampler.

use core::f32::consts::TAU;

use crate::polyphase::{output_kernel, Kernel, PHASES, TAPS};

/// Total hardware voice slots on an ES5505.
pub const VOICE_COUNT: usize = 32;

/// Number of stereo TDM output buses (`CA1:CA0` = `0..=3`).
pub const BUS_COUNT: usize = 4;

/// Number of external 20-bit word-addressed sample banks (`BS` = `0..=1`).
pub const BANK_COUNT: usize = 2;

/// Maximum 16-bit words addressable per sample bank (`2^20` = 1,048,576 words = 2 MiB).
pub const BANK_WORDS: u32 = 1 << 20;

/// Default master clock in Hz.
pub const CLOCK_EPS_HZ: u32 = 10_000_000;

/// Fractional address bits in native ES5505 `Q20.9` voice registers.
pub const ADDR_FRAC_BITS: u32 = 9;

/// Integer word address bits per bank (`A19..A0`).
pub const ADDR_INT_BITS: u32 = 20;

/// Full 29-bit unsigned `Q20.9` address accumulator mask (`0x1fff_ffff`).
pub const ADDR_MASK: u32 = (1 << (ADDR_INT_BITS + ADDR_FRAC_BITS)) - 1;

/// Fractional mask (`0x01ff`) within a `Q20.9` voice accumulator.
pub const FRAC_MASK: u32 = (1 << ADDR_FRAC_BITS) - 1;

/// One whole sample step (`512`) in `Q20.9` coordinates (`FC = 0x0400`).
pub const ONE_SAMPLE_Q9: u32 = 1 << ADDR_FRAC_BITS;

/// Raw `FC` register value corresponding to unity playback rate (`1.0x`).
pub const UNITY_FC: u16 = 0x0400;

/// Raw 8-bit `LVOL`/`RVOL` value corresponding to unity gain (`0 dB`, `0xc0`).
pub const UNITY_VOLUME: u8 = 0xc0;

/// Minimum signed 20-bit output bus value (`-524_288`).
pub const BUS_MIN_S20: i32 = -(1 << 19);
/// Maximum positive signed 20-bit output bus value (`+524_287`).
pub const BUS_MAX_S20: i32 = (1 << 19) - 1;

/// Reciprocal scale converting a clamped signed 20-bit bus sample into `[-1.0, +1.0)`.
pub const BUS_NORM_F32: f32 = 1.0_f32 / 524_288.0_f32;

// --- Voice Control Register (`CR`) bit definitions (ES5505 layout) ---

/// Stop bit 0 (set by hardware when a non-looping voice crosses its end boundary).
pub const CR_STOP0: u16 = 0x0001;
/// Stop bit 1 (host-controlled voice halt bit).
pub const CR_STOP1: u16 = 0x0002;
/// Mask covering both voice stop bits (`STOP1 | STOP0`).
pub const CR_STOP_MASK: u16 = CR_STOP0 | CR_STOP1;
/// Sample bank select (`0` = Bank 0, `1` = Bank 1).
pub const CR_BS: u16 = 0x0004;
/// Loop enable (`0` = one-shot, `1` = loop active).
pub const CR_LPE: u16 = 0x0008;
/// Bidirectional (ping-pong) loop enable when paired with [`CR_LPE`].
pub const CR_BLE: u16 = 0x0010;
/// Mask covering loop mode bits (`BLE | LPE`).
pub const CR_LOOP_MASK: u16 = CR_BLE | CR_LPE;
/// Voice interrupt enable on loop/end boundary crossing.
pub const CR_IRQE: u16 = 0x0020;
/// Playback direction (`0` = forward, `1` = reverse).
pub const CR_DIR: u16 = 0x0040;
/// Pending interrupt flag for this voice.
pub const CR_IRQ: u16 = 0x0080;
/// Stereo output channel assignment mask (`CA1:CA0`, bits `9:8`).
pub const CR_CA_MASK: u16 = 0x0300;
/// Pole-3 filter mode selector bit (`LP3`).
pub const CR_LP3: u16 = 0x0400;
/// Pole-4 filter mode selector bit (`LP4`).
pub const CR_LP4: u16 = 0x0800;
/// Filter topology mask (`LP4 | LP3`, bits `11:10`).
pub const CR_LP_MASK: u16 = CR_LP3 | CR_LP4;
/// Upper nibble of ES5505 `CR` always reads back high (`0xf000`).
pub const CR_HIGH_ONES: u16 = 0xf000;

/// Idle bit of the `IRQV` global interrupt vector (`0x80` = no active IRQ latched).
pub const IRQV_IDLE: u8 = 0x80;

// --- `SERMODE` (Page >= 0x40, reg 0x08) bit definitions ---

/// Enables on-chip 10-bit pot/wheel A/D conversion into `PAR[15:6]`.
pub const SERMODE_AD: u16 = 0x0001;
/// Chip test mode flag.
pub const SERMODE_TEST: u16 = 0x0002;
/// Serial framing format (`0` = Sony, `1` = Burr-Brown TDM).
pub const SERMODE_SONY_BB: u16 = 0x0004;
/// Bits `10:3` of `SERMODE` read back high on ES5505 (`0x07f8`).
const SERMODE_FIXED_ONES: u16 = 0x07f8;

/// Host 68000 asynchronous bus byte-lane strobe mask (`UDS`/`LDS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteMask {
    /// Full 16-bit word transfer (`D15..D0`).
    Word,
    /// Upper byte lane only (`D15..D8`, 68000 `UDS`).
    Upper,
    /// Lower byte lane only (`D7..D0`, 68000 `LDS`).
    Lower,
}

impl ByteMask {
    #[inline]
    pub const fn low(self) -> bool {
        matches!(self, Self::Word | Self::Lower)
    }

    #[inline]
    pub const fn high(self) -> bool {
        matches!(self, Self::Word | Self::Upper)
    }

    #[inline]
    fn merge(self, previous: u16, data: u16, writable: u16) -> u16 {
        let lanes = match self {
            Self::Word => 0xffff,
            Self::Upper => 0xff00,
            Self::Lower => 0x00ff,
        };
        let bits = lanes & writable;
        (previous & !bits) | (data & bits)
    }
}

/// Stereo buses in channel-assignment order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum StereoBus {
    Aux = 0,
    Fx1 = 1,
    Fx2 = 2,
    Dry = 3,
}

/// Four-pole cascaded digital filter modes (`LP4:LP3` in `CR[11:10]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FilterMode {
    /// Poles 1–2 low-pass (`K1`), poles 3–4 high-pass (`K2`).
    Lp2Hp2 = 0,
    /// Poles 1–3 low-pass (`K1`), pole 4 high-pass (`K2`).
    Lp3Hp1 = 1,
    /// Poles 1–2 low-pass (`K1`), poles 3–4 low-pass (`K2`).
    Lp2Lp2 = 2,
    /// Poles 1–3 low-pass (`K1`), pole 4 low-pass (`K2`).
    Lp3Lp1 = 3,
}

impl FilterMode {
    #[inline]
    pub const fn from_cr(control: u16) -> Self {
        match (control >> 10) & 3 {
            0 => Self::Lp2Hp2,
            1 => Self::Lp3Hp1,
            2 => Self::Lp2Lp2,
            _ => Self::Lp3Lp1,
        }
    }
}

/// Read-only view of the two 20-bit word-addressed sample banks (`BS = 0` and `BS = 1`).
pub trait SampleMemory {
    /// Fetch one signed 16-bit PCM sample at 20-bit `word_addr` (`0..1_048_576`) in `bank` (`0..=1`).
    fn read_word(&self, bank: u8, word_addr: u32) -> i16;
}

/// Two borrowed PCM slices backing Bank 0 and Bank 1 without heap allocation.
#[derive(Clone, Copy, Debug, Default)]
pub struct DualBankSlices<'a> {
    pub bank0: &'a [i16],
    pub bank1: &'a [i16],
}

impl SampleMemory for DualBankSlices<'_> {
    #[inline]
    fn read_word(&self, bank: u8, word_addr: u32) -> i16 {
        let slice = if (bank & 1) == 0 {
            self.bank0
        } else {
            self.bank1
        };
        let idx = (word_addr & (BANK_WORDS - 1)) as usize;
        if idx < slice.len() {
            slice[idx]
        } else {
            0
        }
    }
}

/// Allows the host to update the interrupting voice at its chip tick.
pub struct VoiceIrqContext<'a> {
    voice: &'a mut Es5505Voice,
    acknowledge: bool,
}

impl VoiceIrqContext<'_> {
    /// Clear the latched interrupt after this callback returns.
    pub fn acknowledge_irq(&mut self) {
        self.acknowledge = true;
    }

    pub fn set_accum_q9(&mut self, accum: u32) {
        self.voice.accum = accum & ADDR_MASK;
    }

    pub fn set_direction(&mut self, reverse: bool) {
        self.voice.control = (self.voice.control & !CR_DIR) | if reverse { CR_DIR } else { 0 };
    }

    /// Set the loop mode using the `CR_LPE` and `CR_BLE` bits.
    pub fn set_loop_mode(&mut self, mode: u16) {
        self.voice.control = (self.voice.control & !CR_LOOP_MASK) | (mode & CR_LOOP_MASK);
    }

    #[inline]
    pub fn control(&self) -> u16 {
        self.voice.control
    }

    #[inline]
    pub fn accum_q9(&self) -> u32 {
        self.voice.accum
    }

    /// Rewrites loop `start` and `end` in whole sample words.
    #[inline]
    pub fn set_loop_words(&mut self, start_word: u32, end_word: u32) {
        self.set_loop_q9(start_word << ADDR_FRAC_BITS, end_word << ADDR_FRAC_BITS);
    }

    /// Rewrites raw `Q20.9` `start` and `end` registers (masking bits `4:0` per ES5505 hardware).
    #[inline]
    pub fn set_loop_q9(&mut self, start_q9: u32, end_q9: u32) {
        self.voice.start = start_q9 & (ADDR_MASK & !0x1f_u32);
        self.voice.end = end_q9 & (ADDR_MASK & !0x1f_u32);
    }

    #[inline]
    pub fn set_fc(&mut self, fc: u16) {
        self.voice.fc = fc & 0xfffe;
    }

    #[inline]
    pub fn set_filters(&mut self, k1: u16, k2: u16) {
        self.voice.k1 = k1 & 0xfff0;
        self.voice.k2 = k2 & 0xfff0;
    }

    #[inline]
    pub fn set_volumes(&mut self, lvol: u8, rvol: u8) {
        self.voice.lvol = lvol;
        self.voice.rvol = rvol;
    }

    #[inline]
    pub fn stop(&mut self) {
        self.voice.control |= CR_STOP0;
    }
}

/// Hardware `IRQB` line transitions and voice interrupt notifications.
pub trait IrqCallback {
    /// Invoked whenever the active-low hardware interrupt pin changes assertion state.
    #[inline]
    fn on_irq_line(&mut self, _asserted: bool) {}

    /// Invoked when `voice` latches into `IRQV`.
    #[inline]
    fn on_voice_irq(&mut self, _voice: u8, _ctx: &mut VoiceIrqContext<'_>) {}
}

/// Zero-cost no-op interrupt sink when external IRQ handling is unused.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoIrq;

impl IrqCallback for NoIrq {}

impl<F: FnMut(bool)> IrqCallback for F {
    #[inline]
    fn on_irq_line(&mut self, asserted: bool) {
        self(asserted);
    }
}

static VOLUME_TABLE: [i32; 256] = make_volume_table();

const fn make_volume_table() -> [i32; 256] {
    let mut table = [0_i32; 256];
    let mut i = 0_usize;
    while i < 256 {
        let exponent = ((i >> 4) & 0x0f) as u32;
        let mantissa = ((i & 0x0f) | 0x10) as u32;
        table[i] = ((mantissa << 11) >> (16 - exponent)) as i32;
        i += 1;
    }
    table
}

/// Look up the linear Q11 gain for a volume register.
#[inline]
pub fn volume_gain_q11(reg: u8) -> i32 {
    VOLUME_TABLE[reg as usize]
}

#[inline]
fn apply_volume(sample: i32, reg: u8) -> i32 {
    let prod = (sample as i64) * i64::from(volume_gain_q11(reg));
    (prod >> 11) as i32
}

#[inline]
const fn interpolate_q9(sample1: i32, sample2: i32, accum_q9: u32) -> i32 {
    let frac = (accum_q9 & FRAC_MASK) as i32;
    let inv = (ONE_SAMPLE_Q9 as i32) - frac;
    (sample1 * inv + sample2 * frac) >> ADDR_FRAC_BITS
}

#[inline]
const fn lowpass_pole(sample: i32, cutoff: u16, prev: i32) -> i32 {
    let k12 = (cutoff >> 4) as i64;
    let diff = (sample as i64) - (prev as i64);
    (((k12 * diff) / 4096) + (prev as i64)) as i32
}

#[inline]
const fn highpass_pole(sample: i32, cutoff: u16, prev_out: i32, prev_in: i32) -> i32 {
    let k12 = (cutoff >> 4) as i64;
    let feedback = ((k12 * (prev_out as i64)) / 8192) + ((prev_out as i64) / 2);
    ((sample as i64) - (prev_in as i64) + feedback) as i32
}

/// Register and filter state for one voice.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Es5505Voice {
    /// 29-bit `Q20.9` current sample address (`ACC`).
    accum: u32,
    /// 29-bit `Q20.9` loop start register (`STRT`, bits `4:0` cleared).
    start: u32,
    /// 29-bit `Q20.9` loop end register (`END`, bits `4:0` cleared).
    end: u32,
    /// Six internal 4-pole filter state registers: `[O1(n-1), O2(n-1), O2(n-2), O3(n-1), O3(n-2), O4(n-1)]`.
    poles: [i32; 6],
    /// Voice control register (`CR`, upper 4 bits always `1`).
    control: u16,
    /// 16-bit frequency count register (`FC`, bit 0 cleared; step = `fc >> 1` in `Q20.9`).
    fc: u16,
    /// Filter coefficient 1 (`K1`, bits `3:0` cleared).
    k1: u16,
    /// Filter coefficient 2 (`K2`, bits `3:0` cleared).
    k2: u16,
    /// 8-bit floating-point left volume (`LVOL`).
    lvol: u8,
    /// 8-bit floating-point right volume (`RVOL`).
    rvol: u8,
    _pad: [u8; 2],
}

const _: () = assert!(core::mem::size_of::<Es5505Voice>() == 48);

impl Default for Es5505Voice {
    fn default() -> Self {
        Self::new()
    }
}

impl Es5505Voice {
    /// Reset state starts stopped, with both volume registers set to `0x80`.
    #[inline]
    pub const fn new() -> Self {
        Self {
            accum: 0,
            start: 0,
            end: 0,
            poles: [0; 6],
            control: CR_HIGH_ONES | CR_STOP_MASK,
            fc: 0,
            k1: 0,
            k2: 0,
            lvol: 0x80,
            rvol: 0x80,
            _pad: [0; 2],
        }
    }

    pub const fn accum(&self) -> u32 {
        self.accum
    }

    pub const fn start(&self) -> u32 {
        self.start
    }

    pub const fn end(&self) -> u32 {
        self.end
    }

    pub const fn control(&self) -> u16 {
        self.control
    }

    pub const fn fc(&self) -> u16 {
        self.fc
    }

    pub const fn k1(&self) -> u16 {
        self.k1
    }

    pub const fn k2(&self) -> u16 {
        self.k2
    }

    pub const fn lvol(&self) -> u8 {
        self.lvol
    }

    pub const fn rvol(&self) -> u8 {
        self.rvol
    }

    pub const fn poles(&self) -> &[i32; 6] {
        &self.poles
    }

    #[inline]
    pub const fn is_stopped(&self) -> bool {
        (self.control & CR_STOP_MASK) != 0
    }

    #[inline]
    pub const fn bank(&self) -> u8 {
        ((self.control >> 2) & 1) as u8
    }

    #[inline]
    pub const fn bus_index(&self) -> usize {
        ((self.control >> 8) & 3) as usize
    }

    #[inline]
    fn apply_filters(&mut self, mut sample: i32) -> i32 {
        // Pole 1: low-pass (K1)
        sample = lowpass_pole(sample, self.k1, self.poles[0]);
        self.poles[0] = sample;

        // Pole 2: low-pass (K1) with delayed output O2(n-2)
        let prev_o2 = self.poles[1];
        sample = lowpass_pole(sample, self.k1, prev_o2);
        self.poles[2] = prev_o2;
        self.poles[1] = sample;

        // Poles 3 and 4 depend on LP4:LP3
        let prev_o3 = self.poles[3];
        match FilterMode::from_cr(self.control) {
            FilterMode::Lp2Hp2 => {
                sample = highpass_pole(sample, self.k2, prev_o3, self.poles[2]);
                self.poles[4] = prev_o3;
                self.poles[3] = sample;
                sample = highpass_pole(sample, self.k2, self.poles[5], self.poles[4]);
                self.poles[5] = sample;
            }
            FilterMode::Lp3Hp1 => {
                sample = lowpass_pole(sample, self.k1, prev_o3);
                self.poles[4] = prev_o3;
                self.poles[3] = sample;
                sample = highpass_pole(sample, self.k2, self.poles[5], self.poles[4]);
                self.poles[5] = sample;
            }
            FilterMode::Lp2Lp2 => {
                sample = lowpass_pole(sample, self.k2, prev_o3);
                self.poles[4] = prev_o3;
                self.poles[3] = sample;
                sample = lowpass_pole(sample, self.k2, self.poles[5]);
                self.poles[5] = sample;
            }
            FilterMode::Lp3Lp1 => {
                sample = lowpass_pole(sample, self.k1, prev_o3);
                self.poles[4] = prev_o3;
                self.poles[3] = sample;
                sample = lowpass_pole(sample, self.k2, self.poles[5]);
                self.poles[5] = sample;
            }
        }
        sample
    }

    fn advance(&mut self) {
        let reverse = self.control & CR_DIR != 0;
        let step = i32::from(self.fc >> 1);
        let start = self.start as i32;
        let end = self.end as i32;
        let (next, overshoot, boundary) = if reverse {
            let next = self.accum as i32 - step;
            (next, start - next, start)
        } else {
            let next = self.accum as i32 + step;
            (next, next - end, end)
        };

        // The boundary sample is playable. Compare before reducing the
        // accumulator to its register width.
        if overshoot <= 0 {
            self.accum = next as u32;
            return;
        }

        if self.control & CR_IRQE != 0 {
            self.control |= CR_IRQ;
        }
        let width = (end - start).max(0);
        let wrapped = match self.control & CR_LOOP_MASK {
            CR_LPE => {
                // Keep fractional overshoot and allow exact landings on the
                // opposite boundary after a step spanning several loops.
                let distance = if width > 0 {
                    1 + (overshoot - 1) % width
                } else {
                    overshoot
                };
                if reverse {
                    end - distance
                } else {
                    start + distance
                }
            }
            CR_LOOP_MASK => {
                self.control ^= CR_DIR;
                if width == 0 {
                    boundary
                } else {
                    // A wide step can bounce off both ends in a single tick.
                    let traversals = (overshoot - 1) / width;
                    let distance = 1 + (overshoot - 1) % width;
                    if traversals % 2 != 0 {
                        self.control ^= CR_DIR;
                    }
                    if self.control & CR_DIR != 0 {
                        end - distance
                    } else {
                        start + distance
                    }
                }
            }
            _ => {
                self.control |= CR_STOP0;
                boundary
            }
        };
        self.accum = (wrapped as u32) & ADDR_MASK;
    }
}

/// ES5505 register file, voices, and clock state.
#[derive(Clone, Debug)]
#[repr(C)]
pub struct Es5505Core {
    voices: [Es5505Voice; VOICE_COUNT],
    master_clock_hz: u32,
    sample_rate_hz: u32,
    mode: u16,
    par_adc_10bit: u16,
    current_page: u8,
    active_voices: u8,
    irqv: u8,
    irq_asserted: bool,
    voice_index: u8,
    _pad: [u8; 3],
}

const _: () = assert!(core::mem::size_of::<Es5505Core>() == 1556);

impl Default for Es5505Core {
    fn default() -> Self {
        Self::new(CLOCK_EPS_HZ)
    }
}

impl Es5505Core {
    /// Create a reset core, limiting the master clock to `512..=32_000_000` Hz.
    pub const fn new(master_clock_hz: u32) -> Self {
        let clock = Self::bounded_clock(master_clock_hz);
        let active = (VOICE_COUNT - 1) as u8;
        Self {
            voices: [Es5505Voice::new(); VOICE_COUNT],
            master_clock_hz: clock,
            sample_rate_hz: clock / (16 * VOICE_COUNT as u32),
            mode: SERMODE_FIXED_ONES,
            par_adc_10bit: 0,
            current_page: 0,
            active_voices: active,
            irqv: IRQV_IDLE,
            irq_asserted: false,
            voice_index: 0,
            _pad: [0; 3],
        }
    }

    const fn bounded_clock(clock: u32) -> u32 {
        if clock < 512 {
            512
        } else if clock > 32_000_000 {
            32_000_000
        } else {
            clock
        }
    }

    /// Restore reset state while retaining the master clock.
    pub fn reset(&mut self, irq_cb: &mut impl IrqCallback) {
        let was_asserted = self.irq_asserted;
        *self = Self::new(self.master_clock_hz);
        if was_asserted {
            irq_cb.on_irq_line(false);
        }
    }

    /// Update the external `CLKIN` frequency in Hz and recompute the active output sample rate.
    #[inline]
    pub fn set_master_clock_hz(&mut self, master_clock_hz: u32) {
        self.master_clock_hz = Self::bounded_clock(master_clock_hz);
        self.recompute_sample_rate();
    }

    #[inline]
    pub const fn master_clock_hz(&self) -> u32 {
        self.master_clock_hz
    }

    /// Current integer output sample rate `CLKIN / (16 * (ACT + 1))` in Hz.
    #[inline]
    pub const fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    /// Exact floating-point output sample rate `CLKIN / (16.0 * (ACT + 1))` in Hz.
    #[inline]
    pub fn exact_sample_rate_hz(&self) -> f64 {
        f64::from(self.master_clock_hz) / (16.0_f64 * f64::from(self.active_voices + 1))
    }

    /// Raw `ACT` register (`0..=31`, corresponding to `1..=32` active voices).
    #[inline]
    pub const fn active_voices_reg(&self) -> u8 {
        self.active_voices
    }

    /// Number of active voices scanned per output frame (`1..=32`).
    #[inline]
    pub const fn active_voice_count(&self) -> usize {
        (self.active_voices as usize) + 1
    }

    /// Last voice to read sample memory.
    #[inline]
    pub const fn voice_index(&self) -> u8 {
        self.voice_index
    }

    /// Current `IRQB` assertion state (`true` when an unacknowledged voice interrupt is latched).
    #[inline]
    pub const fn irq_asserted(&self) -> bool {
        self.irq_asserted
    }

    /// Set the host-supplied pot/wheel reading returned by `PAR`.
    /// Register reads report this value regardless of the serial mode's A/D bit.
    #[inline]
    pub fn set_pot_adc_10bit(&mut self, value_10bit: u16) {
        self.par_adc_10bit = (value_10bit & 0x03ff) << 6;
    }

    /// Immutable access to all 32 voices for UI telemetry and state snapshots.
    #[inline]
    pub const fn voices(&self) -> &[Es5505Voice; VOICE_COUNT] {
        &self.voices
    }

    #[inline]
    fn recompute_sample_rate(&mut self) {
        let divisor = 16_u32 * (u32::from(self.active_voices) + 1);
        self.sample_rate_hz = self.master_clock_hz / divisor;
    }

    /// Write a register on the currently selected page.
    pub fn write_reg(&mut self, offset: u8, data: u16, mask: ByteMask) {
        let reg = offset & 0x0f;
        match reg {
            0x0d => {
                if mask.low() {
                    self.active_voices = (data & 0x1f) as u8;
                    self.recompute_sample_rate();
                }
                return;
            }
            0x0e => return,
            0x0f => {
                if mask.low() {
                    self.current_page = (data & 0x7f) as u8;
                }
                return;
            }
            _ => {}
        }

        let page = self.current_page;
        let voice = &mut self.voices[(page & 0x1f) as usize];

        if page < 0x20 {
            match reg {
                0x00 => {
                    voice.control = mask.merge(voice.control, data, !CR_HIGH_ONES) | CR_HIGH_ONES
                }
                0x01 => voice.fc = mask.merge(voice.fc, data, 0xfffe),
                0x02 => write_address_high(&mut voice.start, data, mask),
                0x03 => write_address_low(&mut voice.start, data, mask, 0xffe0),
                0x04 => write_address_high(&mut voice.end, data, mask),
                0x05 => write_address_low(&mut voice.end, data, mask, 0xffe0),
                0x06 => voice.k2 = mask.merge(voice.k2, data, 0xfff0),
                0x07 => voice.k1 = mask.merge(voice.k1, data, 0xfff0),
                0x08 if mask.high() => voice.lvol = (data >> 8) as u8,
                0x09 if mask.high() => voice.rvol = (data >> 8) as u8,
                0x0a => write_address_high(&mut voice.accum, data, mask),
                0x0b => write_address_low(&mut voice.accum, data, mask, 0xffff),
                _ => {}
            }
        } else if page < 0x40 {
            match reg {
                0x00 => {
                    voice.control = mask.merge(voice.control, data, !CR_HIGH_ONES) | CR_HIGH_ONES
                }
                0x01..=0x06 => {
                    let pole = &mut voice.poles[POLE_SLOTS[(reg - 1) as usize]];
                    *pole = i32::from(mask.merge(*pole as u16, data, 0xffff) as i16);
                }
                _ => {}
            }
        } else if reg == 0x08 {
            self.mode = mask.merge(self.mode, data, !SERMODE_FIXED_ONES) | SERMODE_FIXED_ONES;
        }
    }

    /// Read a 16-bit register at `offset` (`0x00..=0x0f`) with full hardware side effects
    /// (acknowledging `IRQV` on `0x0e` and servicing stopped-voice ROM reads on `O1(n-1)`).
    pub fn read_reg(
        &mut self,
        offset: u8,
        memory: &impl SampleMemory,
        irq_cb: &mut impl IrqCallback,
    ) -> u16 {
        let reg = offset & 0x0f;
        if reg == 0x0e {
            let latched = u16::from(self.irqv);
            self.acknowledge_irq_internal(irq_cb);
            return latched;
        }
        if (0x20..0x40).contains(&self.current_page) && reg == 0x06 {
            let index = self.current_page & 0x1f;
            let voice = &mut self.voices[usize::from(index)];
            // Taito F3 uses this register to read sample ROM while stopped.
            if voice.is_stopped() {
                self.voice_index = index;
                voice.poles[0] =
                    i32::from(memory.read_word(voice.bank(), voice.accum >> ADDR_FRAC_BITS));
            }
            return voice.poles[0] as u16;
        }
        self.peek_reg(offset)
    }

    /// Inspect a register without acknowledging IRQs or fetching sample memory.
    pub fn peek_reg(&self, offset: u8) -> u16 {
        let reg = offset & 0x0f;
        match reg {
            0x0d => return u16::from(self.active_voices),
            0x0e => return u16::from(self.irqv),
            0x0f => return u16::from(self.current_page),
            _ => {}
        }

        let page = self.current_page;
        let voice = &self.voices[(page & 0x1f) as usize];
        if page < 0x20 {
            match reg {
                0x00 => voice.control,
                0x01 => voice.fc,
                0x02 => (voice.start >> 16) as u16,
                0x03 => voice.start as u16,
                0x04 => (voice.end >> 16) as u16,
                0x05 => voice.end as u16,
                0x06 => voice.k2 & 0xfff0,
                0x07 => voice.k1 & 0xfff0,
                0x08 => u16::from(voice.lvol) << 8,
                0x09 => u16::from(voice.rvol) << 8,
                0x0a => (voice.accum >> 16) as u16,
                0x0b => voice.accum as u16,
                _ => 0,
            }
        } else if page < 0x40 {
            match reg {
                0x00 => voice.control,
                0x01..=0x06 => voice.poles[POLE_SLOTS[(reg - 1) as usize]] as u16,
                _ => 0,
            }
        } else {
            match reg {
                0x08 => self.mode,
                0x09 => self.par_adc_10bit,
                _ => 0,
            }
        }
    }

    #[inline]
    fn acknowledge_irq_internal(&mut self, irq_cb: &mut impl IrqCallback) {
        self.irqv = IRQV_IDLE;
        if self.irq_asserted {
            self.irq_asserted = false;
            irq_cb.on_irq_line(false);
        }
    }

    /// Acknowledge the currently latched `IRQV` interrupt and return its voice index (`0..32`), if any.
    #[inline]
    pub fn acknowledge_irq(&mut self, irq_cb: &mut impl IrqCallback) -> Option<u8> {
        let current = self.irqv;
        self.acknowledge_irq_internal(irq_cb);
        if (current & IRQV_IDLE) == 0 {
            Some(current & 0x1f)
        } else {
            None
        }
    }

    /// Mix one chip cycle into the signed stereo buses.
    pub fn tick_chip(
        &mut self,
        memory: &impl SampleMemory,
        irq_cb: &mut impl IrqCallback,
    ) -> [[i32; 2]; BUS_COUNT] {
        let mut buses = [[0_i32; 2]; BUS_COUNT];
        let limit = self.active_voice_count();

        for index in 0..limit {
            let voice = &mut self.voices[index];
            if !voice.is_stopped() {
                self.voice_index = index as u8;
                let bank = voice.bank();
                let addr = voice.accum >> ADDR_FRAC_BITS;
                let next_addr = (addr + 1) & (BANK_WORDS - 1);
                let first = i32::from(memory.read_word(bank, addr));
                let next = i32::from(memory.read_word(bank, next_addr));
                let interp = interpolate_q9(first, next, voice.accum);
                let filtered = voice.apply_filters(interp);
                let bus = &mut buses[voice.bus_index()];
                bus[0] = bus[0].saturating_add(apply_volume(filtered, voice.lvol));
                bus[1] = bus[1].saturating_add(apply_volume(filtered, voice.rvol));
                voice.advance();
            }

            if voice.control & CR_IRQ != 0 && self.irqv == IRQV_IDLE {
                self.irqv = index as u8;
                voice.control &= !CR_IRQ;
                self.irq_asserted = true;
                irq_cb.on_irq_line(true);
                let mut ctx = VoiceIrqContext {
                    voice,
                    acknowledge: false,
                };
                irq_cb.on_voice_irq(index as u8, &mut ctx);
                if ctx.acknowledge {
                    self.acknowledge_irq_internal(irq_cb);
                }
            }
        }

        for pair in &mut buses {
            pair[0] = pair[0].clamp(BUS_MIN_S20, BUS_MAX_S20);
            pair[1] = pair[1].clamp(BUS_MIN_S20, BUS_MAX_S20);
        }
        buses
    }
}

// High-page filter registers are ordered differently from the voice's delay states.
const POLE_SLOTS: [usize; 6] = [5, 3, 4, 1, 2, 0];

fn write_address_high(address: &mut u32, data: u16, mask: ByteMask) {
    let word = mask.merge((*address >> 16) as u16, data, (ADDR_MASK >> 16) as u16);
    *address = (*address & 0xffff) | (u32::from(word) << 16);
}

fn write_address_low(address: &mut u32, data: u16, mask: ByteMask, writable: u16) {
    let word = mask.merge(*address as u16, data, writable);
    *address = (*address & !0xffff) | u32::from(word);
}

/// Streaming sample-rate converter for the ES5505 stereo buses.
///
/// The core accepts the entire ACT register range for register emulation.
/// Values below the datasheet's serial-output minimum can require more
/// anti-alias filtering than this single-stage converter provides.
#[derive(Clone, Debug)]
#[repr(C)]
pub struct ActResampler {
    history: [[[f32; 2]; TAPS]; BUS_COUNT],
    held: [[f32; 2]; BUS_COUNT],
    dc_in: [[f32; 2]; BUS_COUNT],
    dc_out: [[f32; 2]; BUS_COUNT],
    phase: f64,
    ratio: f64,
    kernel: &'static Kernel,
    host_rate: f32,
    dc_pole: f32,
    cached_clock: u32,
    cached_act: u8,
    head: u8,
    /// Emit stair-stepped zero-order-hold chip samples (retaining ultrasonic DAC images).
    pub raw_output: bool,
    /// Apply the DC blocker to each output channel.
    pub block_dc: bool,
}

impl ActResampler {
    /// Construct a 4-stereo-bus dynamic `ACT` resampler targeting `host_rate` Hz.
    pub fn new(host_rate: f32) -> Self {
        let host = if host_rate.is_finite() && host_rate >= 8_000.0_f32 {
            host_rate
        } else {
            48_000.0_f32
        };
        let mut resampler = Self {
            history: [[[0.0_f32; 2]; TAPS]; BUS_COUNT],
            held: [[0.0_f32; 2]; BUS_COUNT],
            dc_in: [[0.0_f32; 2]; BUS_COUNT],
            dc_out: [[0.0_f32; 2]; BUS_COUNT],
            phase: 1.0_f64,
            ratio: 0.0_f64,
            kernel: output_kernel(1.0, host),
            host_rate: host,
            dc_pole: 1.0_f32 / (1.0_f32 + TAU * 5.0_f32 / host),
            cached_clock: 0,
            cached_act: 0xff,
            head: 0,
            raw_output: false,
            block_dc: false,
        };
        resampler.sync_rate(CLOCK_EPS_HZ, (VOICE_COUNT - 1) as u8);
        resampler
    }

    /// Clear delay histories and reset fractional chip phase without reallocating.
    pub fn reset(&mut self) {
        self.history = [[[0.0_f32; 2]; TAPS]; BUS_COUNT];
        self.held = [[0.0_f32; 2]; BUS_COUNT];
        self.dc_in = [[0.0_f32; 2]; BUS_COUNT];
        self.dc_out = [[0.0_f32; 2]; BUS_COUNT];
        self.phase = 1.0_f64;
        self.head = 0;
    }

    /// Update the host audio callback sample rate (preserving fractional phase continuity).
    pub fn set_host_rate(&mut self, host_rate: f32) {
        let host = if host_rate.is_finite() && host_rate >= 8_000.0_f32 {
            host_rate
        } else {
            48_000.0_f32
        };
        if host != self.host_rate {
            self.host_rate = host;
            self.dc_pole = 1.0_f32 / (1.0_f32 + TAU * 5.0_f32 / host);
            let clock = self.cached_clock;
            let act = self.cached_act;
            self.cached_clock = 0;
            self.sync_rate(clock, act);
        }
    }

    #[inline]
    fn sync_rate(&mut self, clock_hz: u32, act: u8) {
        if clock_hz == self.cached_clock && act == self.cached_act {
            return;
        }
        self.cached_clock = clock_hz;
        self.cached_act = act;

        let chip_hz = f64::from(clock_hz) / (16.0_f64 * f64::from((act & 0x1f) + 1));
        let host_hz = f64::from(self.host_rate);
        self.ratio = chip_hz / host_hz;

        self.kernel = output_kernel(chip_hz as f32, self.host_rate);
    }

    /// Advance one host frame and return the resampled stereo buses.
    pub fn step_frame(
        &mut self,
        core: &mut Es5505Core,
        memory: &impl SampleMemory,
        irq_cb: &mut impl IrqCallback,
    ) -> [[f32; 2]; BUS_COUNT] {
        self.sync_rate(core.master_clock_hz(), core.active_voices_reg());

        while self.phase >= 1.0_f64 {
            self.phase -= 1.0_f64;
            let raw_buses = core.tick_chip(memory, irq_cb);
            self.head = (self.head + 1) % (TAPS as u8);
            let slot = usize::from(self.head);

            let mut b = 0_usize;
            while b < BUS_COUNT {
                let frame = [
                    (raw_buses[b][0] as f32) * BUS_NORM_F32,
                    (raw_buses[b][1] as f32) * BUS_NORM_F32,
                ];
                self.held[b] = frame;
                self.history[b][slot] = frame;
                b += 1;
            }
        }

        let mut out = if self.raw_output {
            self.held
        } else {
            self.reconstruct_all()
        };

        if self.block_dc {
            let mut b = 0_usize;
            while b < BUS_COUNT {
                let mut ch = 0_usize;
                while ch < 2 {
                    let x = out[b][ch];
                    let y = x - self.dc_in[b][ch] + self.dc_pole * self.dc_out[b][ch];
                    self.dc_in[b][ch] = x;
                    self.dc_out[b][ch] = if y.abs() < 1.0e-20_f32 { 0.0_f32 } else { y };
                    out[b][ch] = y;
                    ch += 1;
                }
                b += 1;
            }
        }

        self.phase += self.ratio;
        out
    }

    #[inline]
    fn reconstruct_all(&self) -> [[f32; 2]; BUS_COUNT] {
        let kernel = self.kernel;
        let pos = (self.phase.clamp(0.0_f64, 1.0_f64) as f32) * (PHASES as f32);
        let row = (pos as usize).min(PHASES - 1);
        let mix = pos - (row as f32);
        let head = usize::from(self.head);

        let mut out = [[0.0_f32; 2]; BUS_COUNT];
        let mut k = 0_usize;
        while k < TAPS {
            let c0 = kernel[row][k];
            let c1 = kernel[row + 1][k];
            let tap = c0 + mix * (c1 - c0);
            let idx = (head + TAPS - k) % TAPS;

            let mut b = 0_usize;
            while b < BUS_COUNT {
                let pair = self.history[b][idx];
                out[b][0] += tap * pair[0];
                out[b][1] += tap * pair[1];
                b += 1;
            }
            k += 1;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;
    use core::mem::{size_of, size_of_val};

    const Q: u32 = ONE_SAMPLE_Q9;
    const OPEN: u16 = 0xfff0;
    const LOWPASS: u16 = CR_LP4;
    const HOST: f32 = 48_000.0;
    const EMPTY: DualBankSlices<'static> = DualBankSlices {
        bank0: &[],
        bank1: &[],
    };

    struct Memory<F>(F);

    impl<F: Fn(u8, u32) -> i16> SampleMemory for Memory<F> {
        fn read_word(&self, bank: u8, address: u32) -> i16 {
            (self.0)(bank, address)
        }
    }

    fn word(core: &mut Es5505Core, reg: u8, value: u16) {
        core.write_reg(reg, value, ByteMask::Word);
    }

    fn address(core: &mut Es5505Core, reg: u8, value: u32) {
        word(core, reg, (value >> 16) as u16);
        word(core, reg + 1, value as u16);
    }

    fn voice(
        core: &mut Es5505Core,
        index: u16,
        window: [u32; 2],
        accum: u32,
        fc: u16,
        control: u16,
    ) {
        word(core, 0x0f, index);
        address(core, 0x02, window[0]);
        address(core, 0x04, window[1]);
        address(core, 0x0a, accum);
        word(core, 0x01, fc);
        word(core, 0x06, OPEN);
        word(core, 0x07, OPEN);
        word(core, 0x08, 0xc000);
        word(core, 0x09, 0xc000);
        word(core, 0x00, control);
    }

    fn fetch_pair(core: &mut Es5505Core, first_address: u32) {
        let reads = Cell::new(0);
        let memory = Memory(|bank, addr| {
            let index = reads.get();
            assert!(index < 2);
            assert_eq!(bank, 0);
            assert_eq!(addr, (first_address + index) % BANK_WORDS);
            reads.set(index + 1);
            0
        });
        core.tick_chip(&memory, &mut NoIrq);
        assert_eq!(reads.get(), 2);
    }

    #[test]
    fn state_and_static_table_footprints() {
        let voice = size_of::<Es5505Voice>();
        let core = size_of::<Es5505Core>();
        let resampler = size_of::<ActResampler>();
        let volume = size_of_val(&VOLUME_TABLE);
        let kernels = crate::polyphase::kernel_table_bytes();
        std::println!(
            "ES5505 sizes in bytes: voice {voice}, core {core}, resampler {resampler}, volume table {volume}, shared kernels {kernels}"
        );
        assert_eq!(voice, 48);
        assert_eq!(core, 1556);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(resampler, 1160);
        assert!(resampler <= 1168 && core + resampler < 2800);
        assert_eq!(volume, 1024);
        assert_eq!(kernels, 141_440);
    }

    #[test]
    fn low_page_register_masks_merge_independent_lanes() {
        use ByteMask::{Lower, Upper};

        let mut core = Es5505Core::default();
        word(&mut core, 0x0f, 31);
        assert_eq!(core.peek_reg(0x08), 0x8000);
        assert_eq!(core.peek_reg(0x09), 0x8000);
        for (reg, initial, upper, lower) in [
            (0x00, 0xfbcd, 0xf1cd, 0xf1f7),
            (0x01, 0xabcc, 0xe1cc, 0xe1f6),
            (0x02, 0x0bcd, 0x01cd, 0x01f7),
            (0x03, 0xabc0, 0xe1c0, 0xe1e0),
            (0x04, 0x0bcd, 0x01cd, 0x01f7),
            (0x05, 0xabc0, 0xe1c0, 0xe1e0),
            (0x06, 0xabc0, 0xe1c0, 0xe1f0),
            (0x07, 0xabc0, 0xe1c0, 0xe1f0),
            (0x08, 0xab00, 0xe100, 0xe100),
            (0x09, 0xab00, 0xe100, 0xe100),
            (0x0a, 0x0bcd, 0x01cd, 0x01f7),
            (0x0b, 0xabcd, 0xe1cd, 0xe1f7),
        ] {
            word(&mut core, reg, 0xabcd);
            assert_eq!(core.read_reg(reg, &EMPTY, &mut NoIrq), initial, "{reg:#x}");
            core.write_reg(reg, 0xe122, Upper);
            assert_eq!(core.peek_reg(reg), upper, "{reg:#x}");
            core.write_reg(reg, 0x36f7, Lower);
            assert_eq!(core.peek_reg(reg), lower, "{reg:#x}");
        }
        let v = &core.voices()[31];
        assert_eq!(v.start(), 0x01f7_e1e0);
        assert_eq!(v.end(), 0x01f7_e1e0);
        assert_eq!(v.accum(), 0x01f7_e1f7);
        assert_eq!(v.fc(), 0xe1f6);
        assert_eq!([v.k1(), v.k2()], [0xe1f0; 2]);
        assert_eq!([v.lvol(), v.rvol()], [0xe1; 2]);
        assert_eq!(core.voices()[0].control(), CR_HIGH_ONES | CR_STOP_MASK);
    }

    #[test]
    fn high_page_registers_sign_extend_every_byte_lane() {
        let mut core = Es5505Core::default();
        word(&mut core, 0x0f, 0x3f);
        word(&mut core, 0x00, 0x0a02);
        core.write_reg(0x00, 0x0400, ByteMask::Upper);
        core.write_reg(0x00, 0x0005, ByteMask::Lower);
        word(&mut core, 0x0f, 0x1f);
        assert_eq!(core.peek_reg(0x00), 0xf405);
        word(&mut core, 0x0f, 0x3f);
        assert_eq!(core.peek_reg(0x00), 0xf405);

        for (reg, slot) in [(1, 5), (2, 3), (3, 4), (4, 1), (5, 2), (6, 0)] {
            word(&mut core, reg, 0x91f0);
            assert_eq!(core.voices()[31].poles()[slot], -28_176);
            assert_eq!(core.peek_reg(reg), 0x91f0);
            core.write_reg(reg, 0x3add, ByteMask::Upper);
            assert_eq!(core.voices()[31].poles()[slot], 0x3af0);

            core.voices[31].poles[slot] = 0x80f0;
            core.write_reg(reg, 0x5501, ByteMask::Lower);
            assert_eq!(core.voices()[31].poles()[slot], -32_767);
            assert_eq!(core.peek_reg(reg), 0x8001);

            core.voices[31].poles[slot] = -0x8200;
            core.write_reg(reg, 0x5502, ByteMask::Lower);
            assert_eq!(core.voices()[31].poles()[slot], 0x7e02);
            assert_eq!(core.peek_reg(reg), 0x7e02);
        }
    }

    #[test]
    fn stopped_voice_rom_readback_uses_the_selected_bank() {
        let memory = DualBankSlices {
            bank0: &[111, -2222, 3333],
            bank1: &[4444, 5555, -6666],
        };
        let mut core = Es5505Core::default();
        for (bank, expected) in [(0, 3333_i16), (CR_BS, -6666)] {
            word(&mut core, 0x0f, 5);
            word(&mut core, 0x00, CR_STOP0 | bank);
            address(&mut core, 0x0a, 2 * Q + Q / 2);
            word(&mut core, 0x0f, 0x25);
            word(&mut core, 0x06, 42);
            assert_eq!(core.peek_reg(0x06), 42);
            assert_eq!(core.read_reg(0x06, &memory, &mut NoIrq) as i16, expected);
            assert_eq!(core.peek_reg(0x06) as i16, expected);
            assert_eq!(core.voice_index(), 5);
        }
        word(&mut core, 0x00, 0);
        word(&mut core, 0x06, 42);
        assert_eq!(core.read_reg(0x06, &memory, &mut NoIrq), 42);
    }

    #[test]
    fn global_registers_and_clock_limits() {
        let mut core = Es5505Core::new(0);
        assert_eq!(core.master_clock_hz(), 512);
        assert_eq!(core.sample_rate_hz(), 1);
        assert_eq!(Es5505Core::new(u32::MAX).master_clock_hz(), 32_000_000);
        core.set_master_clock_hz(u32::MAX);
        assert_eq!(core.master_clock_hz(), 32_000_000);
        core.set_master_clock_hz(0);
        assert_eq!(core.master_clock_hz(), 512);
        core.set_master_clock_hz(CLOCK_EPS_HZ);
        assert_eq!(core.exact_sample_rate_hz(), 19_531.25);

        for page in [0x00, 0x25, 0x40, 0xff] {
            word(&mut core, 0x0f, page);
            core.write_reg(0x0f, 0x0001, ByteMask::Upper);
            assert_eq!(core.peek_reg(0x0f), page & 0x7f);
            word(&mut core, 0x0d, 0xfff4);
            assert_eq!(core.peek_reg(0x0d), 20);
            core.write_reg(0x0d, 0x0005, ByteMask::Upper);
            assert_eq!(core.peek_reg(0x0d), 20);
            core.write_reg(0x0d, 0x00e0, ByteMask::Lower);
            assert_eq!(core.peek_reg(0x0d), 0);
            assert_eq!(core.active_voice_count(), 1);
            assert_eq!(core.sample_rate_hz(), 625_000);
            word(&mut core, 0x0e, 1);
            assert_eq!(core.peek_reg(0x0e), 0x80);
        }

        word(&mut core, 0x08, 0xb103);
        assert_eq!(core.peek_reg(0x08), 0xb7fb);
        core.write_reg(0x08, 0x6007, ByteMask::Upper);
        assert_eq!(core.peek_reg(0x08), 0x67fb);
        core.write_reg(0x08, 0xf004, ByteMask::Lower);
        assert_eq!(core.peek_reg(0x08), 0x67fc);
        core.set_pot_adc_10bit(0xf2ab);
        word(&mut core, 0x09, 0xffff);
        assert_eq!(core.peek_reg(0x09), 0xaac0);
        core.write_reg(0x08, SERMODE_AD, ByteMask::Lower);
        assert_eq!(core.peek_reg(0x09), 0xaac0);
    }

    #[test]
    fn unity_half_and_double_pitch_interpolate_and_isolate_banks() {
        let bank0 = [0, 16, 32, 48, 64, 80, 96];
        let bank1 = bank0.map(|sample| -sample);
        let memory = DualBankSlices {
            bank0: &bank0,
            bank1: &bank1,
        };
        for (fc, bank, pcm, expected) in [
            (UNITY_FC, 0, [0, 16, 32, 48], [0, 12, 28, 44]),
            (0x0200, 0, [0, 8, 16, 24], [0, 4, 12, 20]),
            (0x0800, CR_BS, [0, -32, -64, -96], [0, -28, -60, -92]),
        ] {
            let mut core = Es5505Core::default();
            voice(&mut core, 0, [0, 6 * Q], 0, fc, LOWPASS | bank);
            for index in 0..4 {
                let accum = core.voices()[0].accum();
                assert_eq!(accum, index as u32 * (u32::from(fc) / 2));
                let addr = accum >> ADDR_FRAC_BITS;
                let first = memory.read_word(core.voices()[0].bank(), addr);
                let next = memory.read_word(core.voices()[0].bank(), addr + 1);
                assert_eq!(
                    interpolate_q9(i32::from(first), i32::from(next), accum),
                    pcm[index]
                );
                // The open four-pole filter rounds toward its previous state.
                assert_eq!(core.tick_chip(&memory, &mut NoIrq)[0], [expected[index]; 2]);
            }
        }
    }

    #[test]
    fn oneshots_play_the_boundary_then_stop_and_latch_irq() {
        for (direction, order, stopped_at) in
            [(0, [0, 1, 2, 3], 3 * Q), (CR_DIR | CR_BLE, [3, 2, 1, 0], 0)]
        {
            let mut core = Es5505Core::default();
            voice(
                &mut core,
                0,
                [0, 3 * Q],
                order[0] * Q,
                UNITY_FC,
                LOWPASS | CR_IRQE | direction,
            );
            for (tick, addr) in order.into_iter().enumerate() {
                assert!(!core.voices()[0].is_stopped());
                assert!(!core.irq_asserted());
                fetch_pair(&mut core, addr);
                assert_eq!(core.irq_asserted(), tick == 3);
            }
            assert_eq!(core.voices()[0].accum(), stopped_at);
            assert_eq!(core.voices()[0].control() & CR_STOP_MASK, CR_STOP0);
            assert_eq!(core.peek_reg(0x0e), 0);
            let memory = Memory(|_, _| panic!("stopped voice read sample memory"));
            assert_eq!(core.tick_chip(&memory, &mut NoIrq), [[0; 2]; BUS_COUNT]);
        }
    }

    #[test]
    fn unidirectional_loops_keep_sample_order_and_fractional_overshoot() {
        for (direction, order, accum, expected) in [
            (0, [0, 1, 2, 3, 1, 2, 3, 1], 0x600, 0x1e0),
            (CR_DIR, [3, 2, 1, 0, 2, 1, 0, 2], 0x080, 0x4a0),
        ] {
            let mut core = Es5505Core::default();
            let control = CR_LPE | direction;
            voice(&mut core, 0, [0, 3 * Q], order[0] * Q, UNITY_FC, control);
            for addr in order {
                fetch_pair(&mut core, addr);
            }
            assert_eq!(core.voices()[0].control() & CR_DIR, direction);

            voice(&mut core, 0, [0x20, 0x640], accum, UNITY_FC, control);
            fetch_pair(&mut core, accum / Q);
            assert_eq!(core.voices()[0].accum(), expected);
        }
    }

    #[test]
    fn bidirectional_loop_reflects_at_both_ends_and_folds_wide_steps() {
        let mut core = Es5505Core::default();
        let control = CR_LPE | CR_BLE;
        voice(&mut core, 0, [0, 3 * Q], 0, UNITY_FC, control);
        for (addr, reverse) in [
            (0, false),
            (1, false),
            (2, false),
            (3, true),
            (2, true),
            (1, true),
            (0, false),
            (1, false),
        ] {
            fetch_pair(&mut core, addr);
            assert_eq!(core.voices()[0].control() & CR_DIR != 0, reverse);
        }

        let wide_fc = (7 * Q) as u16;
        voice(&mut core, 0, [0, Q], 0, wide_fc, control);
        fetch_pair(&mut core, 0);
        assert_eq!(core.voices()[0].accum(), Q / 2);
        assert_ne!(core.voices()[0].control() & CR_DIR, 0);
        fetch_pair(&mut core, 0);
        assert_eq!(core.voices()[0].accum(), Q);
        assert_eq!(core.voices()[0].control() & CR_DIR, 0);

        voice(&mut core, 0, [0, Q], 0, wide_fc, CR_LPE);
        fetch_pair(&mut core, 0);
        assert_eq!(core.voices()[0].accum(), Q / 2);
    }

    #[test]
    fn forward_boundary_crossing_precedes_29_bit_wrap() {
        let end = 0x1fff_ffe0;
        for (mode, expected) in [(0, end), (CR_LPE, 2 * Q + 384)] {
            let mut core = Es5505Core::default();
            voice(
                &mut core,
                0,
                [2 * Q, end],
                end - 128,
                UNITY_FC,
                CR_IRQE | mode,
            );
            fetch_pair(&mut core, 0x000f_ffff);
            assert_eq!(core.voices()[0].accum(), expected);
            assert_eq!(core.voices()[0].is_stopped(), mode == 0);
            assert_eq!(core.peek_reg(0x0e), 0);
        }
    }

    #[test]
    fn equal_boundaries_keep_loops_running_and_stop_oneshots() {
        for (mode, expected_accum, direction) in
            [(0, Q, 0), (CR_LPE, 2 * Q, 0), (CR_LPE | CR_BLE, Q, CR_DIR)]
        {
            let mut core = Es5505Core::default();
            voice(&mut core, 0, [Q, Q], Q, 0, CR_IRQE | mode);
            fetch_pair(&mut core, 1);
            assert!(!core.irq_asserted());
            assert!(!core.voices()[0].is_stopped());
            word(&mut core, 0x01, UNITY_FC);
            fetch_pair(&mut core, 1);
            assert_eq!(core.peek_reg(0x0e), 0);
            assert_eq!(core.voices()[0].accum(), expected_accum);
            assert_eq!(core.voices()[0].is_stopped(), mode == 0);
            assert_eq!(core.voices()[0].control() & CR_DIR, direction);
        }
    }

    #[test]
    fn filter_topologies_distinguish_dc_and_attenuate_nyquist() {
        let mut attenuated_peaks = [0; 4];
        for (index, mode) in [
            FilterMode::Lp2Hp2,
            FilterMode::Lp3Hp1,
            FilterMode::Lp2Lp2,
            FilterMode::Lp3Lp1,
        ]
        .into_iter()
        .enumerate()
        {
            let control = (mode as u16) << 10;
            assert_eq!(FilterMode::from_cr(control | CR_HIGH_ONES), mode);
            let mut dc = Es5505Voice {
                control,
                k1: 0xc000,
                k2: 0xc000,
                ..Es5505Voice::new()
            };
            let mut final_dc = 0;
            for _ in 0..256 {
                final_dc = dc.apply_filters(8192);
            }
            if index < 2 {
                assert_eq!(final_dc, 0, "{mode:?}");
            } else {
                assert!((final_dc - 8192).abs() <= 12, "{mode:?}: {final_dc}");
            }

            let mut open = Es5505Voice {
                control,
                k1: OPEN,
                k2: OPEN,
                ..Es5505Voice::new()
            };
            let mut closed = Es5505Voice { k1: 0x2000, ..open };
            let mut open_peak = 0;
            for index in 0..256 {
                let input = if index % 2 == 0 { 12_000 } else { -12_000 };
                let high = open.apply_filters(input);
                let low = closed.apply_filters(input);
                if index >= 128 {
                    open_peak = open_peak.max(high.abs());
                    attenuated_peaks[usize::from(mode as u8)] =
                        attenuated_peaks[usize::from(mode as u8)].max(low.abs());
                }
            }
            assert!(open_peak > 10_000, "{mode:?}: {open_peak}");
            assert!(attenuated_peaks[index] * 50 < open_peak, "{mode:?}");
        }
        assert!(attenuated_peaks[3] < attenuated_peaks[2]);
    }

    #[test]
    fn volume_table_is_monotonic_and_multiplies_with_arithmetic_floor() {
        assert!((0..=0x0f).all(|value| volume_gain_q11(value) == 0));
        assert!((0..0xff).all(|value| volume_gain_q11(value) <= volume_gain_q11(value + 1)));
        assert_eq!(volume_gain_q11(UNITY_VOLUME), 2048);
        assert_eq!(volume_gain_q11(0xb0), 1024);
        assert_eq!(volume_gain_q11(0xff), 31_744);
        assert_eq!(apply_volume(-7, 0xb0), -4);
        assert_eq!(apply_volume(12_345, UNITY_VOLUME), 12_345);
        assert_eq!(apply_volume(-12_345, UNITY_VOLUME), -12_345);
    }

    #[test]
    fn irqv_prioritizes_active_slots_and_acknowledges_on_read_or_reset() {
        let mut core = Es5505Core::default();
        word(&mut core, 0x0d, 7);
        for index in [9, 5, 2] {
            voice(&mut core, index, [0, 0], 0, UNITY_FC, CR_IRQE);
        }
        let mut edges = std::vec::Vec::new();
        let mut log_edge = |asserted| edges.push(asserted);
        core.tick_chip(&EMPTY, &mut log_edge);
        assert!(core.irq_asserted());
        assert!(!core.voices()[9].is_stopped());
        assert_ne!(core.voices()[5].control() & CR_IRQ, 0);
        for page in [0, 0x20, 0x40] {
            word(&mut core, 0x0f, page);
            word(&mut core, 0x0e, 0xff);
            assert_eq!(core.peek_reg(0x0e), 2);
            assert!(core.irq_asserted());
        }
        assert_eq!(core.read_reg(0x0e, &EMPTY, &mut log_edge), 2);
        assert!(!core.irq_asserted());
        assert_eq!(core.peek_reg(0x0e), 0x80);
        core.tick_chip(&EMPTY, &mut log_edge);
        assert_eq!(core.peek_reg(0x0e), 5);
        assert!(core.irq_asserted());
        core.reset(&mut log_edge);
        assert!(!core.irq_asserted());
        assert_eq!(core.peek_reg(0x0e), 0x80);
        assert_eq!(core.acknowledge_irq(&mut log_edge), None);
        assert_eq!(edges, [true, false, true, false]);
    }

    #[test]
    fn irq_callback_updates_the_loop_and_rearms_within_one_host_frame() {
        #[derive(Default)]
        struct Sequencer {
            hits: u32,
            edges: u32,
            asserted: bool,
        }

        impl IrqCallback for Sequencer {
            fn on_irq_line(&mut self, asserted: bool) {
                assert_ne!(self.asserted, asserted);
                self.asserted = asserted;
                self.edges += 1;
            }

            fn on_voice_irq(&mut self, slot: u8, ctx: &mut VoiceIrqContext<'_>) {
                assert!(self.asserted);
                assert_eq!(slot, 0);
                assert_ne!(ctx.control() & CR_IRQE, 0);
                self.hits += 1;
                let head = self.hits * 4;
                let reverse = self.hits % 2 == 0;
                ctx.set_loop_words(head, head + 1);
                ctx.set_direction(reverse);
                ctx.set_loop_mode(CR_LPE | if reverse { CR_BLE } else { 0 });
                ctx.set_accum_q9(!ADDR_MASK | (if reverse { head } else { head + 1 }) * Q);
                ctx.acknowledge_irq();
            }
        }

        let mut core = Es5505Core::default();
        voice(&mut core, 0, [0, 0], 0, UNITY_FC, CR_LPE | CR_IRQE);
        word(&mut core, 0x0d, 7);
        let mut resampler = ActResampler::new(8_000.0);
        let mut seq = Sequencer::default();
        resampler.step_frame(&mut core, &EMPTY, &mut seq);
        assert_eq!(seq.hits, 1);
        resampler.step_frame(&mut core, &EMPTY, &mut seq);
        assert_eq!(seq.hits, 10);
        assert_eq!(seq.edges, 20);
        assert!(!seq.asserted);
        assert_eq!(core.peek_reg(0x0e), 0x80);
        assert_eq!(core.voices()[0].start(), 40 * Q);
        assert_eq!(core.voices()[0].end(), 41 * Q);
        assert_eq!(core.voices()[0].accum(), 40 * Q);
        assert_eq!(
            core.voices()[0].control() & (CR_DIR | CR_LOOP_MASK),
            CR_DIR | CR_LPE | CR_BLE
        );
    }

    #[test]
    fn output_buses_clamp_both_signs_and_stay_isolated() {
        let memory = DualBankSlices {
            bank0: &[32_767, -32_768, 1024, -2048, 3072, -4096],
            bank1: &[],
        };
        let mut core = Es5505Core::default();
        for index in 0..VOICE_COUNT as u16 {
            let accum = u32::from(index % 2) * Q;
            voice(&mut core, index, [accum, accum], accum, 0, LOWPASS);
            word(&mut core, 0x08, if index % 2 == 0 { 0xff00 } else { 0 });
            word(&mut core, 0x09, if index % 2 == 0 { 0 } else { 0xff00 });
        }
        assert_eq!(
            core.tick_chip(&memory, &mut NoIrq),
            [[524_287, -524_288], [0; 2], [0; 2], [0; 2]]
        );

        core.reset(&mut NoIrq);
        let mut expected = [[0; 2]; BUS_COUNT];
        for (index, bus) in [
            StereoBus::Aux,
            StereoBus::Fx1,
            StereoBus::Fx2,
            StereoBus::Dry,
        ]
        .into_iter()
        .enumerate()
        {
            let word_index = index + 2;
            let accum = word_index as u32 * Q;
            voice(
                &mut core,
                index as u16,
                [accum, accum],
                accum,
                0,
                LOWPASS | (u16::from(bus as u8) << 8),
            );
            word(&mut core, 0x09, 0xb000);
            let sample = i32::from(memory.bank0[word_index]);
            let filtered = sample - sample.signum() * 4;
            expected[index] = [filtered, filtered >> 1];
        }
        assert_eq!(core.tick_chip(&memory, &mut NoIrq), expected);
    }

    #[test]
    fn resampler_preserves_dc_across_live_act_switches() {
        let memory = Memory(|_, _| 16_384);
        let mut core = Es5505Core::default();
        voice(&mut core, 0, [0, 0], 0, 0, LOWPASS);
        let mut resampler = ActResampler::new(HOST);
        let expected = 16_380.0 * BUS_NORM_F32;
        let mut previous = expected;
        for _ in 0..256 {
            resampler.step_frame(&mut core, &memory, &mut NoIrq);
        }
        for act in [31, 20, 13, 7, 31] {
            word(&mut core, 0x0d, act);
            for _ in 0..128 {
                let out = resampler.step_frame(&mut core, &memory, &mut NoIrq);
                assert!((out[0][0] - expected).abs() < 1e-6, "ACT={act}");
                assert!((out[0][0] - previous).abs() < 1e-4, "ACT={act}");
                previous = out[0][0];
            }
        }
    }

    #[test]
    fn live_act_switches_preserve_sine_phase_continuity() {
        let amplitude = 20_000.0;
        let period = 128.0;
        let frequency = 220.0;
        // After a clock increase, samples still in the FIR history can advance
        // at the new clock. Bound that transient using the largest rate change
        // in this sweep, with margin for reconstruction.
        let max_delta = 1.25 * (32.0 / 8.0) * core::f64::consts::TAU * frequency * amplitude
            / f64::from(HOST)
            * f64::from(BUS_NORM_F32);
        let memory = Memory(|_, addr| {
            let phase = core::f64::consts::TAU * f64::from(addr % 128) / period;
            (amplitude * phase.sin()) as i16
        });
        let mut core = Es5505Core::default();
        voice(&mut core, 0, [0, 0x1fff_ffe0], 0, UNITY_FC, LOWPASS);
        let mut resampler = ActResampler::new(HOST);
        let mut previous = 0.0_f32;
        let mut peak = 0.0_f32;
        for (segment, act) in [31, 7, 31, 7, 31].into_iter().enumerate() {
            word(&mut core, 0x0d, act);
            let count =
                (frequency * period * f64::from(Q) / core.exact_sample_rate_hz()).round() as u16;
            word(&mut core, 0x01, count * 2);
            for frame in 0..512 {
                let phase_before = resampler.phase;
                let out = resampler.step_frame(&mut core, &memory, &mut NoIrq)[0][0];
                if segment != 0 && frame == 0 {
                    let expected =
                        phase_before.fract() + core.exact_sample_rate_hz() / f64::from(HOST);
                    assert!((resampler.phase - expected).abs() < 1e-12, "ACT={act}");
                }
                if segment != 0 || frame >= 128 {
                    assert!(
                        f64::from((out - previous).abs()) < max_delta,
                        "ACT={act}, frame={frame}: {previous} -> {out}"
                    );
                    peak = peak.max(out.abs());
                }
                previous = out;
            }
        }
        assert!(peak > 0.9 * amplitude as f32 * BUS_NORM_F32);
    }

    fn tone_levels(act: u16, raw: bool, tone: f64, frequencies: [f64; 2]) -> [f64; 2] {
        let mut core = Es5505Core::default();
        word(&mut core, 0x0d, act);
        voice(&mut core, 0, [0, 0x1fff_ffe0], 0, UNITY_FC, LOWPASS);
        let chip_rate = core.exact_sample_rate_hz();
        let memory = Memory(|_, addr| {
            let phase = core::f64::consts::TAU * tone * f64::from(addr) / chip_rate;
            (24_000.0 * phase.sin()) as i16
        });
        let mut resampler = ActResampler::new(HOST);
        resampler.raw_output = raw;
        for _ in 0..512 {
            resampler.step_frame(&mut core, &memory, &mut NoIrq);
        }

        let mut sums = [[0.0_f64; 2]; 2];
        let count = 4800;
        for index in 0..count {
            let n = f64::from(index);
            let window = 0.5 - 0.5 * (core::f64::consts::TAU * n / f64::from(count)).cos();
            let sample =
                window * f64::from(resampler.step_frame(&mut core, &memory, &mut NoIrq)[0][0]);
            for (pair, hz) in sums.iter_mut().zip(frequencies) {
                let phase = core::f64::consts::TAU * hz * n / f64::from(HOST);
                let (sin, cos) = phase.sin_cos();
                pair[0] += sample * cos;
                pair[1] += sample * sin;
            }
        }
        sums.map(|[re, im]| re.hypot(im) * 4.0 / f64::from(count))
    }

    #[test]
    fn upsampling_suppresses_the_first_chip_image() {
        let tone = 10_000.0;
        let image = 10_000_000.0 / (16.0 * 21.0) - tone;
        let [raw_tone, raw_image] = tone_levels(20, true, tone, [tone, image]);
        let [filtered_tone, filtered_image] = tone_levels(20, false, tone, [tone, image]);
        assert!(raw_tone > 0.03 && filtered_tone > 0.03);
        assert!(raw_image / raw_tone > 0.1);
        assert!(
            filtered_image / filtered_tone < 0.001,
            "image / tone: {}",
            filtered_image / filtered_tone
        );
    }

    #[test]
    fn downsampling_filters_ultrasonic_tones_before_decimation() {
        let tone = 30_000.0;
        let alias = f64::from(HOST) - tone;
        let [raw_alias, _] = tone_levels(7, true, tone, [alias, tone]);
        let [filtered_alias, _] = tone_levels(7, false, tone, [alias, tone]);
        assert!(raw_alias > 0.02);
        assert!(
            filtered_alias < 0.01 * raw_alias,
            "alias / raw: {}",
            filtered_alias / raw_alias
        );
    }

    #[test]
    fn dc_blocker_drains_and_host_rate_change_preserves_phase() {
        let memory = Memory(|_, _| 16_384);
        let mut core = Es5505Core::default();
        voice(&mut core, 0, [0, 0], 0, 0, LOWPASS);
        let mut resampler = ActResampler::new(HOST);
        resampler.block_dc = true;
        let mut peak = 0.0_f32;
        let mut tail = 0.0_f32;
        for _ in 0..24_000 {
            tail = resampler.step_frame(&mut core, &memory, &mut NoIrq)[0][0];
            peak = peak.max(tail.abs());
        }
        assert!(peak > 0.02);
        assert!(tail.abs() < 1e-6);
        let phase = resampler.phase;
        let pole = resampler.dc_pole;
        assert!(phase > 0.0 && phase != 1.0);
        resampler.set_host_rate(44_100.0);
        assert_eq!(resampler.phase, phase);
        assert_eq!(resampler.ratio, core.exact_sample_rate_hz() / 44_100.0);
        assert!(resampler.dc_pole < pole);
    }

    #[test]
    fn new_clamps_master_clock_to_documented_bounds() {
        assert_eq!(Es5505Core::new(0).master_clock_hz(), 512);
        assert_eq!(Es5505Core::new(32_000_000).master_clock_hz(), 32_000_000);
        assert_eq!(Es5505Core::new(u32::MAX).master_clock_hz(), 32_000_000);
    }

    #[test]
    fn default_core_uses_full_voice_count_and_documented_rate_formula() {
        let core = Es5505Core::new(4_000_000);
        assert_eq!(core.active_voices_reg(), 31);
        assert_eq!(core.active_voice_count(), 32);
        assert_eq!(core.exact_sample_rate_hz(), 4_000_000.0 / (16.0 * 32.0));
        assert!(core.sample_rate_hz() > 0);
    }

    #[test]
    fn tick_chip_is_deterministic_for_identical_state() {
        let memory = Memory(|_, _| 0_i16);
        let mut a = Es5505Core::default();
        let mut b = Es5505Core::default();
        voice(&mut a, 0, [0, Q], 0, UNITY_FC, 0);
        voice(&mut b, 0, [0, Q], 0, UNITY_FC, 0);
        for _ in 0..8 {
            let out_a = a.tick_chip(&memory, &mut NoIrq);
            let out_b = b.tick_chip(&memory, &mut NoIrq);
            assert_eq!(out_a, out_b);
        }
    }

    #[test]
    fn resampler_invalid_host_rate_preserves_phase() {
        let memory = Memory(|_, _| 0_i16);
        let mut core = Es5505Core::default();
        voice(&mut core, 0, [0, Q], 0, UNITY_FC, 0);
        let mut resampler = ActResampler::new(HOST);
        let _ = resampler.step_frame(&mut core, &memory, &mut NoIrq);
        let phase = resampler.phase;
        resampler.set_host_rate(f32::NAN);
        assert_eq!(resampler.phase, phase);
    }

    #[test]
    fn tick_chip_empty_memory_output_is_finite_and_reproducible() {
        let memory = Memory(|_, _| 0_i16);
        let mut core = Es5505Core::default();
        voice(&mut core, 0, [0, Q], 0, UNITY_FC, 0);
        let out1 = core.tick_chip(&memory, &mut NoIrq);
        let mut core2 = Es5505Core::default();
        voice(&mut core2, 0, [0, Q], 0, UNITY_FC, 0);
        let out2 = core2.tick_chip(&memory, &mut NoIrq);
        assert_eq!(out1, out2);
    }
}
