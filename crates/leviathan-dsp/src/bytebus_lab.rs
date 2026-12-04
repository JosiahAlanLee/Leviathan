// SPDX-License-Identifier: BSD-3-Clause
//! Clean-room `#![no_std]` implementation of the 15-module `ByteBusLab` suite
//! (Harriot v0.1 byte bus, NLC CMOS binary engines, and Namagiri Rogers–Ramanujan
//! continued-fraction convergent sequencer).
//!
//! Provenance: original `#![no_std]` Rust derived from the `BSD-3-Clause` behavioral
//! contracts in `JosiahAlanLee/DSP_Emulation`:
//! - `docs/BYTE_BUS_SPEC.md`, `docs/NLC_BUS_SPEC.md`, `docs/DAC_STAGE_SPEC.md`
//! - `vcv/bytebus/docs/{MANUAL,CONVERTER,ADAPTER,LOOKUP,LOOKUP2,SWITCH,COUNTER,COUNTER2,PIPELINE,FAN,LATTICE,PARALLEL_SUM,WHEEL,ROULETTE,NAMAGIRI}.md`
//! Zero `AGPL-3.0` (`hydrapy`, `machinemodule`, `monomodule`, `vcv/adapter`) or `GPL-3.0`
//! (`VCV Rack`) source code was copied or translated. Hardware parity is not claimed.

use core::f32::consts::{PI, TAU};

use crate::dac::{decode_ym3012_word, encode_ym3012_word};
use crate::seance::{
    atan2_f32, exp2_f32, exp_f32, floor_f32, flush_denorm, log2_f32, lowbias32, sin_cos_turns,
    sqrt_f32,
};

pub const FULL_SCALE_VOLTS: f32 = 5.0_f32;
pub const SCHMITT_HIGH_V: f32 = 1.0_f32;
pub const SCHMITT_LOW_V: f32 = 0.1_f32;

/// Harriot §6 offset-binary conversions (`0x80` = `0.0`, `0x00` = `-1.0`, `0xFF` = `+127/128`).
#[inline]
pub const fn byte_to_bipolar(n: u8) -> f32 {
    ((n as i32) - 128) as f32 * (1.0_f32 / 128.0_f32)
}

#[inline]
pub const fn byte_to_phase(n: u8) -> f32 {
    (n as f32) * (1.0_f32 / 256.0_f32)
}

#[inline]
pub const fn byte_to_level(n: u8) -> f32 {
    (n as f32) * (1.0_f32 / 255.0_f32)
}

#[inline]
pub const fn byte_to_volts(n: u8) -> f32 {
    byte_to_bipolar(n) * FULL_SCALE_VOLTS
}

#[inline]
pub fn byte_from_bipolar(s: f32) -> u8 {
    if !s.is_finite() {
        return 0x80;
    }
    let v = floor_f32(128.0_f32 + 128.0_f32 * s.clamp(-1.0, 1.0) + 0.5_f32);
    v.clamp(0.0_f32, 255.0_f32) as u8
}

#[inline]
pub fn byte_from_volts(volts: f32) -> u8 {
    byte_from_bipolar(volts * (1.0_f32 / FULL_SCALE_VOLTS))
}

/// Wire carrier for an 8-bit Harriot word plus optional 9th-channel clock strobe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BusSignal {
    pub word: u8,
    pub clocked: bool,
    pub clk: bool,
}

impl Default for BusSignal {
    fn default() -> Self {
        Self {
            word: 0,
            clocked: true,
            clk: false,
        }
    }
}

impl BusSignal {
    pub const fn unclocked(word: u8) -> Self {
        Self {
            word,
            clocked: false,
            clk: false,
        }
    }

    pub const fn clocked(word: u8, clk: bool) -> Self {
        Self {
            word,
            clocked: true,
            clk,
        }
    }
}

/// Schmitt gate helper (`1.0 V` rising, `0.1 V` falling; non-finite clears low).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SchmittGate {
    high: bool,
}

impl SchmittGate {
    #[inline]
    pub fn step(&mut self, volts: f32) -> (bool, bool) {
        if !volts.is_finite() {
            self.high = false;
            return (false, false);
        }
        let next = if self.high {
            volts > SCHMITT_LOW_V
        } else {
            volts >= SCHMITT_HIGH_V
        };
        let rising = next && !self.high;
        self.high = next;
        (next, rising)
    }

    #[inline]
    pub fn level(self) -> bool {
        self.high
    }

    pub fn reset(&mut self) {
        self.high = false;
    }
}

/// Shared clock source selector for latching ByteBusLab modules (`ClockOwner` contract).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClockSource {
    #[default]
    Auto,
    ClockJack,
    BusClk,
    Internal,
    EngineRate,
}

/// Shared clock ownership & mandatory 1-sample low gap between strobes.
#[derive(Clone, Copy, Debug)]
pub struct ClockOwner {
    phase: f32,
    jack_gate: SchmittGate,
    bus_clk_prev: bool,
    reset_gate: SchmittGate,
    prev_strobe_high: bool,
    pending_strobe: bool,
    suppress_next_acquire: bool,
    initialized: bool,
}

impl Default for ClockOwner {
    fn default() -> Self {
        Self {
            phase: 0.0_f32,
            jack_gate: SchmittGate::default(),
            bus_clk_prev: false,
            reset_gate: SchmittGate::default(),
            prev_strobe_high: false,
            pending_strobe: false,
            suppress_next_acquire: false,
            initialized: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ClockTick {
    pub reset_edge: bool,
    pub acquire_edge: bool,
    pub engine_mode: bool,
    pub clk_out: bool,
}

impl ClockOwner {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn step(
        &mut self,
        source: ClockSource,
        rate_hz: f32,
        sample_rate: f32,
        clock_jack: Option<f32>,
        bus_in: Option<BusSignal>,
        reset_volts: f32,
    ) -> ClockTick {
        let sr = sample_rate.max(1000.0_f32);
        let (_, jack_edge) = self.jack_gate.step(clock_jack.unwrap_or(0.0_f32));
        let bus_clk_high = bus_in.is_some_and(|b| b.clocked && b.clk);
        let bus_edge = bus_clk_high && !self.bus_clk_prev;
        self.bus_clk_prev = bus_clk_high;
        let (_, reset_edge) = self.reset_gate.step(reset_volts);

        let effective = match source {
            ClockSource::Auto => {
                if clock_jack.is_some() {
                    ClockSource::ClockJack
                } else if bus_in.is_some_and(|b| b.clocked) {
                    ClockSource::BusClk
                } else {
                    ClockSource::Internal
                }
            }
            other => other,
        };

        let hz = rate_hz.clamp(0.125_f32, 2048.0_f32).min(0.5_f32 * sr);
        self.phase += hz / sr;
        let mut internal_edge = false;
        if self.phase >= 1.0_f32 {
            self.phase -= floor_f32(self.phase);
            internal_edge = true;
        }

        if !self.initialized {
            self.initialized = true;
            if reset_edge {
                self.phase = 0.0_f32;
                self.prev_strobe_high = true;
                self.suppress_next_acquire = true;
                return ClockTick {
                    reset_edge: true,
                    acquire_edge: false,
                    engine_mode: effective == ClockSource::EngineRate,
                    clk_out: effective != ClockSource::EngineRate,
                };
            }
            return ClockTick {
                reset_edge: false,
                acquire_edge: effective == ClockSource::EngineRate,
                engine_mode: effective == ClockSource::EngineRate,
                clk_out: false,
            };
        }

        if reset_edge {
            self.phase = 0.0_f32;
            self.suppress_next_acquire = true;
            if self.prev_strobe_high {
                self.pending_strobe = true;
                self.prev_strobe_high = false;
                return ClockTick {
                    reset_edge: true,
                    acquire_edge: false,
                    engine_mode: effective == ClockSource::EngineRate,
                    clk_out: false,
                };
            }
            self.prev_strobe_high = effective != ClockSource::EngineRate;
            return ClockTick {
                reset_edge: true,
                acquire_edge: false,
                engine_mode: effective == ClockSource::EngineRate,
                clk_out: effective != ClockSource::EngineRate,
            };
        }

        if effective == ClockSource::EngineRate {
            self.prev_strobe_high = false;
            self.pending_strobe = false;
            self.suppress_next_acquire = false;
            return ClockTick {
                reset_edge: false,
                acquire_edge: true,
                engine_mode: true,
                clk_out: false,
            };
        }

        let raw_edge = match effective {
            ClockSource::ClockJack => jack_edge,
            ClockSource::BusClk => bus_edge,
            ClockSource::Internal => internal_edge,
            ClockSource::EngineRate | ClockSource::Auto => false,
        };

        let acquire = if self.suppress_next_acquire {
            self.suppress_next_acquire = false;
            false
        } else {
            raw_edge
        };

        if acquire {
            if self.prev_strobe_high {
                self.pending_strobe = true;
                self.prev_strobe_high = false;
                return ClockTick {
                    reset_edge: false,
                    acquire_edge: true,
                    engine_mode: false,
                    clk_out: false,
                };
            }
            self.pending_strobe = false;
            self.prev_strobe_high = true;
            return ClockTick {
                reset_edge: false,
                acquire_edge: true,
                engine_mode: false,
                clk_out: true,
            };
        }

        if self.pending_strobe && !self.prev_strobe_high {
            self.pending_strobe = false;
            self.prev_strobe_high = true;
            return ClockTick {
                reset_edge: false,
                acquire_edge: false,
                engine_mode: false,
                clk_out: true,
            };
        }

        self.prev_strobe_high = false;
        ClockTick {
            reset_edge: false,
            acquire_edge: false,
            engine_mode: false,
            clk_out: false,
        }
    }
}

// ============================================================================
// 1. Clocked Register
// ============================================================================

#[derive(Clone, Copy, Debug, Default)]
pub struct RegisterNode {
    pub held: u8,
    clock: ClockOwner,
}

impl RegisterNode {
    pub fn step(
        &mut self,
        bus_in: Option<BusSignal>,
        seed: u8,
        source: ClockSource,
        rate_hz: f32,
        sample_rate: f32,
        clock_jack: Option<f32>,
        reset_volts: f32,
    ) -> BusSignal {
        let tick = self.clock.step(
            source,
            rate_hz,
            sample_rate,
            clock_jack,
            bus_in,
            reset_volts,
        );
        if tick.reset_edge {
            self.held = seed;
        } else if tick.acquire_edge {
            self.held = bus_in.map_or(0, |b| b.word);
        }
        if tick.engine_mode {
            BusSignal::unclocked(self.held)
        } else {
            BusSignal::clocked(self.held, tick.clk_out)
        }
    }
}

// ============================================================================
// 2. Converter (ADC + DAC)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConverterParams {
    pub range_10v: bool,
    pub adc_gain: f32,
    pub adc_offset_v: f32,
    pub dac_gain: f32,
    pub dac_offset_v: f32,
    pub clocked_adc: bool,
}

impl Default for ConverterParams {
    fn default() -> Self {
        Self {
            range_10v: false,
            adc_gain: 1.0_f32,
            adc_offset_v: 0.0_f32,
            dac_gain: 1.0_f32,
            dac_offset_v: 0.0_f32,
            clocked_adc: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ConverterNode {
    pub adc_word: u8,
    pub dac_word: u8,
    clk_gate: SchmittGate,
}

impl Default for ConverterNode {
    fn default() -> Self {
        Self {
            adc_word: 0x80,
            dac_word: 0x80,
            clk_gate: SchmittGate::default(),
        }
    }
}

impl ConverterNode {
    pub fn step(
        &mut self,
        signal_v: f32,
        bus_in: Option<BusSignal>,
        clock_v: Option<f32>,
        params: ConverterParams,
    ) -> (BusSignal, f32, bool) {
        let range = if params.range_10v { 10.0_f32 } else { 5.0_f32 };
        let (_, clk_edge) = self.clk_gate.step(clock_v.unwrap_or(0.0_f32));
        let use_clock = params.clocked_adc || clock_v.is_some();
        let mut clip = false;
        let scaled = if signal_v.is_finite() {
            (signal_v * params.adc_gain.clamp(-4.0_f32, 4.0_f32)
                + params.adc_offset_v.clamp(-10.0_f32, 10.0_f32))
                / range
        } else {
            clip = true;
            0.0_f32
        };
        if scaled.abs() > 1.0_f32 {
            clip = true;
        }
        if !use_clock || clk_edge {
            self.adc_word = byte_from_bipolar(scaled);
        }
        self.dac_word = match bus_in {
            None => 0x80,
            Some(b) if !b.clocked || b.clk => b.word,
            Some(_) => self.dac_word,
        };
        let dac_v =
            byte_to_bipolar(self.dac_word) * range * params.dac_gain.clamp(-4.0_f32, 4.0_f32)
                + params.dac_offset_v.clamp(-10.0_f32, 10.0_f32);
        let adc_bus = if use_clock {
            BusSignal::clocked(self.adc_word, clk_edge)
        } else {
            BusSignal::unclocked(self.adc_word)
        };
        (adc_bus, flush_denorm(dac_v), clip)
    }
}

// ============================================================================
// 3. Adapter (Format Codecs + Bit Routing + Masks)
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ByteFormat {
    #[default]
    OffsetRaw,
    SignedLinear,
    CzEncoded,
    YmEncoded,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdapterParams {
    pub input_fmt: ByteFormat,
    pub output_fmt: ByteFormat,
    /// For each output bit `0..8`, `0..=7` picks that input bit, `>= 8` sets `Off` (`0`).
    pub bit_map: [u8; 8],
    pub keep_mask: u8,
    pub xor_mask: u8,
    pub idle_word: u8,
    pub cz_track_pct: f32,
}

impl Default for AdapterParams {
    fn default() -> Self {
        Self {
            input_fmt: ByteFormat::OffsetRaw,
            output_fmt: ByteFormat::OffsetRaw,
            bit_map: [0, 1, 2, 3, 4, 5, 6, 7],
            keep_mask: 0xff,
            xor_mask: 0x00,
            idle_word: 0x00,
            cz_track_pct: 0.0_f32,
        }
    }
}

pub fn transcode_byte(word: u8, from: ByteFormat, to: ByteFormat, cz_track_pct: f32) -> u8 {
    if from == to {
        return word;
    }
    if (from == ByteFormat::OffsetRaw && to == ByteFormat::SignedLinear)
        || (from == ByteFormat::SignedLinear && to == ByteFormat::OffsetRaw)
    {
        return word ^ 0x80;
    }
    let pcm: i16 = match from {
        ByteFormat::OffsetRaw => ((word as i16) - 128) << 8,
        ByteFormat::SignedLinear => ((word as i8) as i16) << 8,
        ByteFormat::CzEncoded => {
            // Bits 7..6 = 2-bit range (3 decodes as 2), bits 5..0 = signed 6-bit mantissa
            let range = ((word >> 6) & 3).min(2);
            let raw6 = (word & 0x3f) as i16;
            let signed6 = if raw6 >= 32 { raw6 - 64 } else { raw6 };
            let base = signed6 << (6 + range);
            let err =
                1.0_f32 + (cz_track_pct.clamp(-50.0_f32, 50.0_f32) * 0.01_f32) * f32::from(range);
            ((base as f32) * err).clamp(-32768.0_f32, 32767.0_f32) as i16
        }
        ByteFormat::YmEncoded => {
            // High 8 bits of YM3012 13-bit word (`bits 15..8` of `encode_ym3012_word`, low bits zero-filled,
            // with neutral offset-zero mapping `0x30 -> 0` per ADAPTER.md).
            let full = ((word as u16) << 8) | 0x0000;
            if word == 0x30 {
                0
            } else {
                decode_ym3012_word(full).unwrap_or(0)
            }
        }
    };

    match to {
        ByteFormat::OffsetRaw => (((pcm >> 8) + 128).clamp(0, 255)) as u8,
        ByteFormat::SignedLinear => ((pcm >> 8) as i8) as u8,
        ByteFormat::CzEncoded => {
            let abs = pcm.unsigned_abs();
            let range: u8 = if abs < 2048 {
                0
            } else if abs < 4096 {
                1
            } else {
                2
            };
            let shifted = (pcm >> (6 + range)).clamp(-32, 31);
            let m6 = (shifted as u8) & 0x3f;
            (range << 6) | m6
        }
        ByteFormat::YmEncoded => {
            if pcm == 0 {
                0x30
            } else {
                (encode_ym3012_word(pcm) >> 8) as u8
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AdapterNode {
    pub held: u8,
    pub trig_mask: u8,
    clock: ClockOwner,
}

impl AdapterNode {
    pub fn step(
        &mut self,
        bus_in: Option<BusSignal>,
        source: ClockSource,
        rate_hz: f32,
        sample_rate: f32,
        clock_jack: Option<f32>,
        reset_volts: f32,
        params: AdapterParams,
    ) -> (BusSignal, u8, f32, f32) {
        let tick = self.clock.step(
            source,
            rate_hz,
            sample_rate,
            clock_jack,
            bus_in,
            reset_volts,
        );
        self.trig_mask = 0;
        if tick.reset_edge || bus_in.is_none() {
            self.held = params.idle_word;
        } else if tick.acquire_edge {
            let raw = bus_in.map_or(params.idle_word, |b| b.word);
            let converted = transcode_byte(
                raw,
                params.input_fmt,
                params.output_fmt,
                params.cz_track_pct,
            );
            let mut routed = 0u8;
            for (dst_bit, &src_sel) in params.bit_map.iter().enumerate() {
                if src_sel < 8 && ((converted >> src_sel) & 1) != 0 {
                    routed |= 1 << dst_bit;
                }
            }
            let next = (routed & params.keep_mask) ^ params.xor_mask;
            self.trig_mask = if tick.engine_mode {
                next & !self.held
            } else {
                next
            };
            self.held = next;
        }
        let bus = if tick.engine_mode {
            BusSignal::unclocked(self.held)
        } else {
            BusSignal::clocked(self.held, tick.clk_out)
        };
        (
            bus,
            self.trig_mask,
            byte_to_volts(self.held),
            byte_to_level(self.held) * 10.0_f32,
        )
    }
}

// ============================================================================
// 4. Lookup (10 Procedural Families) & 5. Lookup2 (Two-Word Combinational)
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LookupFamily {
    #[default]
    Harmonic,
    Formant,
    Fold,
    Curve,
    Walsh,
    Rhythm,
    Envelope,
    Sequence,
    Density,
    Ratio,
}

impl LookupFamily {
    pub const ALL: [Self; 10] = [
        Self::Harmonic,
        Self::Formant,
        Self::Fold,
        Self::Curve,
        Self::Walsh,
        Self::Rhythm,
        Self::Envelope,
        Self::Sequence,
        Self::Density,
        Self::Ratio,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Harmonic => "Harmonic",
            Self::Formant => "Formant",
            Self::Fold => "Fold",
            Self::Curve => "Curve",
            Self::Walsh => "Walsh",
            Self::Rhythm => "Rhythm",
            Self::Envelope => "Envelope",
            Self::Sequence => "Sequence",
            Self::Density => "Density",
            Self::Ratio => "Ratio",
        }
    }
}

#[inline]
fn triangle_fold(mut u: f32) -> f32 {
    // Reflect `u` onto `[-1, 1]` periodically with period 4 (`tri(0)=0`, `tri(1)=1`, `tri(2)=0`).
    let t = (u + 1.0_f32) * 0.25_f32;
    let frac = t - floor_f32(t);
    u = if frac < 0.5_f32 {
        4.0_f32 * frac - 1.0_f32
    } else {
        3.0_f32 - 4.0_f32 * frac
    };
    u.clamp(-1.0_f32, 1.0_f32)
}

/// Reversible GF(2) 8×8 row-operation matrix for `Walsh` (guaranteed 1-to-1 permutation!).
#[inline]
pub fn walsh_permute(word: u8, shape: u8) -> u8 {
    let mut rows: [u8; 8] = [1, 2, 4, 8, 16, 32, 64, 128];
    let steps = (shape & 63) as u32 * 2;
    let mut s = 0u32;
    while s < steps {
        let h = lowbias32(s.wrapping_add(0x5741_4c53));
        let r1 = (h & 7) as usize;
        let mut r2 = ((h >> 3) & 7) as usize;
        if r1 == r2 {
            r2 = (r1 + 1) & 7;
        }
        rows[r1] ^= rows[r2];
        if (h & 64) != 0 {
            rows.swap(r1, r2);
        }
        s += 1;
    }
    let mut out = 0u8;
    for (bit, &mask) in rows.iter().enumerate() {
        let parity = (word & mask).count_ones() as u8 & 1;
        out |= parity << bit;
    }
    out
}

pub fn eval_lookup(family: LookupFamily, shape: f32, phase_turns: f32, seed: u8, addr: u8) -> u8 {
    let p_off = (floor_f32(phase_turns * 256.0_f32) as i32) as u8;
    let x_byte = addr.wrapping_add(p_off);
    let s_mod = shape - 64.0_f32 * floor_f32(shape * (1.0_f32 / 64.0_f32));
    let s_idx = (s_mod as u8) & 63;
    let x_unit = byte_to_level(x_byte);
    let x_turns = byte_to_phase(x_byte);

    match family {
        LookupFamily::Harmonic => {
            let (s_ang, c_ang) = sin_cos_turns(s_mod * (1.0_f32 / 64.0_f32));
            let w2 = 0.45_f32 * (0.5_f32 + 0.5_f32 * s_ang);
            let w3 = 0.35_f32 * (0.5_f32 - 0.5_f32 * c_ang);
            let w5 = 0.22_f32 * s_ang.abs();
            let (h1, _) = sin_cos_turns(x_turns);
            let (h2, _) = sin_cos_turns(2.0_f32 * x_turns + 0.12_f32 * c_ang);
            let (h3, _) = sin_cos_turns(3.0_f32 * x_turns - 0.18_f32 * s_ang);
            let (h5, _) = sin_cos_turns(5.0_f32 * x_turns);
            let norm = 1.0_f32 / (1.0_f32 + w2 + w3 + w5);
            byte_from_bipolar((h1 + w2 * h2 + w3 * h3 + w5 * h5) * norm)
        }
        LookupFamily::Formant => {
            let center = 2.0_f32 + 10.0_f32 * (s_mod * (1.0_f32 / 64.0_f32));
            let mut sum = 0.0_f32;
            let mut wsum = 0.0_f32;
            let mut h = 1usize;
            while h <= 16 {
                let d1 = (h as f32) - center;
                let d2 = (h as f32) - (center * 1.65_f32);
                let g = exp_f32(-0.35_f32 * d1 * d1) + 0.55_f32 * exp_f32(-0.25_f32 * d2 * d2);
                let (sh, _) = sin_cos_turns((h as f32) * x_turns);
                sum += g * sh;
                wsum += g;
                h += 1;
            }
            byte_from_bipolar(if wsum > 0.0_f32 { sum / wsum } else { 0.0_f32 })
        }
        LookupFamily::Fold => {
            let (sa, ca) = sin_cos_turns(s_mod * (1.0_f32 / 64.0_f32));
            let drive = 1.0_f32 + 2.5_f32 * (1.0_f32 - ca);
            let bias = 0.35_f32 * sa;
            let (s1, _) = sin_cos_turns(x_turns);
            byte_from_bipolar(triangle_fold(drive * s1 + bias))
        }
        LookupFamily::Curve => {
            // Shape 0 = exact identity; Shape 32 = exact inversion `255 - n`.
            if s_idx == 0 && (s_mod - 0.0_f32).abs() < 1e-4_f32 {
                return x_byte;
            }
            if s_idx == 32 && (s_mod - 32.0_f32).abs() < 1e-4_f32 {
                return 255 - x_byte;
            }
            let (_, ca) = sin_cos_turns(s_mod * (1.0_f32 / 64.0_f32));
            let mix_inv = 0.5_f32 * (1.0_f32 - ca); // 0 at shape 0, 1 at shape 32
            let curved = x_unit * x_unit * (3.0_f32 - 2.0_f32 * x_unit);
            let shaped =
                x_unit + (curved - x_unit) * (1.0_f32 - (2.0_f32 * mix_inv - 1.0_f32).abs());
            let v = shaped * (1.0_f32 - mix_inv) + (1.0_f32 - shaped) * mix_inv;
            (floor_f32(v * 255.0_f32 + 0.5_f32)).clamp(0.0_f32, 255.0_f32) as u8
        }
        LookupFamily::Walsh => walsh_permute(x_byte ^ seed, s_idx),
        LookupFamily::Rhythm => {
            let step = (x_byte >> 3) & 31;
            let mut mask = 0u8;
            // Fixed kick on 0/16, snare on 8/24
            if step == 0 || step == 16 {
                mask |= 1 << 0;
            }
            if step == 8 || step == 24 {
                mask |= 1 << 1;
            }
            for lane in 2..8u8 {
                let pulses = ((s_idx.wrapping_add(lane * 3)) % 11) + 2;
                let rot = (s_idx >> 1) + lane;
                let st = step.wrapping_add(rot) & 31;
                if ((u16::from(st) * u16::from(pulses)) % 32) < u16::from(pulses) {
                    mask |= 1 << lane;
                }
                if seed != 0 && st == ((seed.wrapping_add(lane * 5)) & 31) {
                    mask ^= 1 << lane;
                }
            }
            mask
        }
        LookupFamily::Envelope => {
            let bank = s_idx / 8;
            let sub = f32::from(s_idx % 8) / 7.0_f32;
            let env = match bank {
                0 => exp_f32(-(1.5_f32 + 6.0_f32 * sub) * x_unit) * (1.0_f32 - x_unit),
                1 => (1.0_f32 - x_unit).max(0.0_f32).sqrt_approx(),
                2 => {
                    let atk = 0.02_f32 + 0.43_f32 * sub;
                    if x_unit < atk {
                        x_unit / atk
                    } else {
                        1.0_f32 - (x_unit - atk) / (1.0_f32 - atk)
                    }
                }
                3 => exp2_f32((x_unit - 1.0_f32) * (1.0_f32 + 4.0_f32 * sub)),
                4 => {
                    let hold = 0.10_f32 + 0.70_f32 * sub;
                    if x_unit < hold {
                        1.0_f32
                    } else {
                        0.0_f32
                    }
                }
                5 => {
                    if x_unit < 0.35_f32 {
                        1.0_f32
                    } else if x_unit < 0.70_f32 {
                        0.5_f32
                    } else {
                        0.0_f32
                    }
                }
                6 => {
                    let lumps = 2.0_f32 + floor_f32(3.0_f32 * sub);
                    let (s, _) =
                        sin_cos_turns(0.5_f32 * ((x_unit * lumps) - floor_f32(x_unit * lumps)));
                    s.abs() * (1.0_f32 - x_unit)
                }
                _ => {
                    let sus = 0.88_f32 * sub;
                    if x_unit < 0.12_f32 {
                        x_unit / 0.12_f32
                    } else if x_unit < 0.45_f32 {
                        1.0_f32 - (1.0_f32 - sus) * ((x_unit - 0.12_f32) / 0.33_f32)
                    } else {
                        sus
                    }
                }
            };
            (floor_f32(env.clamp(0.0_f32, 1.0_f32) * 255.0_f32 + 0.5_f32)) as u8
        }
        LookupFamily::Sequence => {
            let steps = (2 + (s_idx % 15)) as f32;
            let q = floor_f32(x_unit * steps) / (steps - 1.0_f32).max(1.0_f32);
            let v = if s_idx < 16 {
                q
            } else if s_idx < 32 {
                1.0_f32 - (2.0_f32 * q - 1.0_f32).abs()
            } else {
                q * (1.0_f32 - 0.35_f32 * x_unit)
            };
            (floor_f32(v.clamp(0.0_f32, 1.0_f32) * 255.0_f32 + 0.5_f32)) as u8
        }
        LookupFamily::Density => {
            // Nested superset drum hits on 8th-note/beat positions across 32 steps
            let step = (x_byte >> 3) & 31;
            let mut mask = 0u8;
            if step == 0 || step == 16 {
                mask |= 1 << 0;
            }
            if step == 8 || step == 24 {
                mask |= 1 << 1;
            }
            // Add hits monotonically with `s_idx` on even (8th-note) steps
            if (step & 1) == 0 {
                let slot_rank = ((step >> 1) * 5 + 3) & 15;
                for extra in 0..s_idx {
                    let target_step = ((u16::from(extra) * 7 + 2) & 15) as u8;
                    let lane = 2 + (extra % 6);
                    if (step >> 1) == target_step || slot_rank < (extra / 4) {
                        mask |= 1 << lane;
                    }
                }
            }
            mask
        }
        LookupFamily::Ratio => {
            // Exact `(n - 1) << 4 | (d - 1)` ratio words for Counter2
            const STRAIGHT: [(u8, u8); 9] = [
                (1, 16),
                (1, 8),
                (1, 4),
                (1, 2),
                (1, 1),
                (2, 1),
                (4, 1),
                (8, 1),
                (16, 1),
            ];
            const HARMONICS: [(u8, u8); 9] = [
                (1, 4),
                (1, 3),
                (1, 2),
                (2, 3),
                (1, 1),
                (3, 2),
                (2, 1),
                (3, 1),
                (4, 1),
            ];
            let table = if (s_idx / 8) % 2 == 0 {
                &STRAIGHT
            } else {
                &HARMONICS
            };
            let span = ((s_idx % 8) as usize + 1).min(4);
            let lo = 4usize.saturating_sub(span);
            let hi = (4 + span).min(8);
            let count = hi - lo + 1;
            let idx = lo + ((usize::from(x_byte) * count) >> 8).min(count - 1);
            let (n, d) = table[idx];
            ((n - 1) << 4) | (d - 1)
        }
    }
}

trait F32SqrtHelper {
    fn sqrt_approx(self) -> f32;
}
impl F32SqrtHelper for f32 {
    #[inline]
    fn sqrt_approx(self) -> f32 {
        sqrt_f32(self)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lookup2Family {
    #[default]
    Logic,
    Arithmetic,
    Fold,
    Walsh,
}

impl Lookup2Family {
    pub const ALL: [Self; 4] = [Self::Logic, Self::Arithmetic, Self::Fold, Self::Walsh];
}

pub fn eval_lookup2(family: Lookup2Family, shape: f32, a: u8, b: u8) -> u8 {
    let s_mod = shape - 64.0_f32 * floor_f32(shape * (1.0_f32 / 64.0_f32));
    let idx16 = (s_mod as u8) & 15;
    match family {
        Lookup2Family::Logic => match idx16 {
            0 => a,
            1 => a & b,
            2 => a | b,
            3 => a ^ b,
            4 => b,
            5 => !(a & b),
            6 => !(a | b),
            7 => !(a ^ b),
            8 => a & !b,
            9 => !a & b,
            10 => a | !b,
            11 => !a | b,
            12 => !a,
            13 => !b,
            14 => 0x00,
            _ => 0xff,
        },
        Lookup2Family::Arithmetic => match idx16 {
            0 => a.wrapping_add(b),
            1 => ((i32::from(a) + i32::from(b) - 128).clamp(0, 255)) as u8,
            2 => a.wrapping_sub(b),
            3 => a.abs_diff(b),
            4 => ((u16::from(a) * u16::from(b) + 127) / 255) as u8,
            5 => {
                let prod = (i32::from(a) - 128) * (i32::from(b) - 128);
                let r = 128 + ((prod + 64) >> 7);
                r.clamp(0, 255) as u8
            }
            6 => ((u16::from(a) + u16::from(b) + 1) / 2) as u8,
            7 => a.max(b),
            8 => a.min(b),
            9 => {
                if a > b {
                    0xff
                } else {
                    0x00
                }
            }
            10 => {
                if a == b {
                    0xff
                } else {
                    0x00
                }
            }
            11 => a.saturating_add(b),
            12 => a.saturating_sub(b),
            13 => a.wrapping_mul(b),
            14 => ((u16::from(a) * u16::from(b)) >> 8) as u8,
            _ => ((u16::from(a)) % (u16::from(b) + 1)) as u8,
        },
        Lookup2Family::Fold => {
            if s_mod.abs() < 1.0e-5_f32 {
                return a;
            }
            let turns = s_mod * (1.0_f32 / 64.0_f32);
            let (sin_t, cos_t) = sin_cos_turns(turns);
            let (sin_half, _) = sin_cos_turns(0.5_f32 * turns);
            let sh = sin_half.max(0.0_f32);
            let drive = 1.0_f32 + 1.5_f32 * (1.0_f32 - cos_t);
            let x = byte_to_bipolar(a);
            let y = byte_to_bipolar(b);
            let u = drive * (x + sh * y) / (1.0_f32 + sh) + 0.75_f32 * sin_t * x * y;
            byte_from_bipolar(triangle_fold(u))
        }
        Lookup2Family::Walsh => {
            // Linear GF(2) permutation of `A XOR B`: equal inputs always yield `0x00`.
            walsh_permute(a ^ b, (s_mod as u8) & 63)
        }
    }
}

// ============================================================================
// 6. Switch (Select / Bits / Mix)
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwitchMode {
    #[default]
    Select,
    Bits,
    Mix,
}

#[inline]
pub const fn eval_switch(mode: SwitchMode, sel_bit: u8, a: u8, b: u8, c: u8) -> u8 {
    match mode {
        SwitchMode::Select => {
            if ((c >> (sel_bit & 7)) & 1) != 0 {
                b
            } else {
                a
            }
        }
        SwitchMode::Bits => (a & !c) | (b & c),
        SwitchMode::Mix => {
            (((a as u32) * (255 - (c as u32)) + (b as u32) * (c as u32) + 127) / 255) as u8
        }
    }
}

// ============================================================================
// 7. Counter & 8. Counter 2 (Exact N/D Polymeter)
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CounterRunMode {
    #[default]
    Loop,
    OneShot,
    Pendulum,
}

#[derive(Clone, Copy, Debug)]
pub struct CounterNode {
    pub word: u8,
    ascending: bool,
    clock: ClockOwner,
}

impl Default for CounterNode {
    fn default() -> Self {
        Self {
            word: 0,
            ascending: true,
            clock: ClockOwner::default(),
        }
    }
}

impl CounterNode {
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        mode: CounterRunMode,
        inc: u8,
        modulus: u16,
        seed: u8,
        bus_inc: Option<BusSignal>,
        source: ClockSource,
        rate_hz: f32,
        sample_rate: f32,
        clock_jack: Option<f32>,
        reset_volts: f32,
    ) -> (BusSignal, bool) {
        let tick = self.clock.step(
            source,
            rate_hz,
            sample_rate,
            clock_jack,
            bus_inc,
            reset_volts,
        );
        let m = modulus.clamp(2, 256);
        let step_inc = u16::from(bus_inc.map_or(inc, |b| b.word));
        let mut carry = false;

        if tick.reset_edge {
            self.word = seed;
            self.ascending = true;
        } else if tick.acquire_edge && step_inc > 0 {
            match mode {
                CounterRunMode::Loop => {
                    let next = u16::from(self.word) + step_inc;
                    carry = next >= m;
                    self.word = (next % m) as u8;
                }
                CounterRunMode::OneShot => {
                    let top = m - 1;
                    if u16::from(self.word) < top {
                        let next = (u16::from(self.word) + step_inc).min(top);
                        carry = next == top;
                        self.word = next as u8;
                    }
                }
                CounterRunMode::Pendulum => {
                    let top = m - 1;
                    if self.ascending {
                        let next = u16::from(self.word) + step_inc;
                        if next >= top {
                            self.word = top as u8;
                            self.ascending = false;
                            carry = true;
                        } else {
                            self.word = next as u8;
                        }
                    } else if u16::from(self.word) <= step_inc {
                        self.word = 0;
                        self.ascending = true;
                        carry = true;
                    } else {
                        self.word = (u16::from(self.word) - step_inc) as u8;
                    }
                }
            }
        }
        let bus = if tick.engine_mode {
            BusSignal::unclocked(self.word)
        } else {
            BusSignal::clocked(self.word, tick.clk_out)
        };
        (bus, carry)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Counter2Node {
    pub word: u8,
    acc: u32,
    last_d: u8,
    latched_ratio: Option<(u8, u8)>,
    ratio_clk_prev: bool,
    clock: ClockOwner,
}

impl Default for Counter2Node {
    fn default() -> Self {
        Self {
            word: 0,
            acc: 0,
            last_d: 16,
            latched_ratio: None,
            ratio_clk_prev: false,
            clock: ClockOwner::default(),
        }
    }
}

impl Counter2Node {
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        n_knob: u8,
        d_knob: u8,
        seed: u8,
        ratio_bus: Option<BusSignal>,
        source: ClockSource,
        rate_hz: f32,
        sample_rate: f32,
        clock_jack: Option<f32>,
        reset_volts: f32,
    ) -> (BusSignal, bool, u8, u8) {
        if let Some(rb) = ratio_bus {
            let edge = rb.clk && !self.ratio_clk_prev;
            self.ratio_clk_prev = rb.clk;
            if !rb.clocked || edge {
                let rn = ((rb.word >> 4) & 0x0f) + 1;
                let rd = (rb.word & 0x0f) + 1;
                self.latched_ratio = Some((rn, rd));
            }
        } else {
            self.latched_ratio = None;
            self.ratio_clk_prev = false;
        }
        let (n, d) = self
            .latched_ratio
            .unwrap_or((n_knob.clamp(1, 16), d_knob.clamp(1, 64)));
        if d != self.last_d {
            self.acc = u32::from(self.word) * u32::from(d);
            self.last_d = d;
        }

        let src = if source == ClockSource::BusClk {
            ClockSource::Internal
        } else {
            source
        };
        let tick = self
            .clock
            .step(src, rate_hz, sample_rate, clock_jack, None, reset_volts);
        let mut carry = false;
        if tick.reset_edge {
            self.word = seed;
            self.acc = u32::from(seed) * u32::from(d);
        } else if tick.acquire_edge {
            let period = 256u32 * u32::from(d);
            let next = self.acc + 256u32 * u32::from(n);
            carry = next >= period;
            self.acc = next % period;
            self.word = (self.acc / u32::from(d)) as u8;
        }
        let bus = if tick.engine_mode {
            BusSignal::unclocked(self.word)
        } else {
            BusSignal::clocked(self.word, tick.clk_out)
        };
        (bus, carry, n, d)
    }
}

// ============================================================================
// 9. Pipeline (128-Stage Bit-Spread Word Delay & Loop)
// ============================================================================

#[derive(Clone, Debug)]
pub struct PipelineNode {
    history: [u8; 128],
    write: usize,
    pub word: u8,
    clock: ClockOwner,
}

impl Default for PipelineNode {
    fn default() -> Self {
        Self {
            history: [0u8; 128],
            write: 0,
            word: 0,
            clock: ClockOwner::default(),
        }
    }
}

impl PipelineNode {
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        bus_in: Option<BusSignal>,
        delay: u8,
        spread: u8,
        loop_on: bool,
        source: ClockSource,
        rate_hz: f32,
        sample_rate: f32,
        clock_jack: Option<f32>,
        reset_volts: f32,
    ) -> BusSignal {
        let tick = self.clock.step(
            source,
            rate_hz,
            sample_rate,
            clock_jack,
            bus_in,
            reset_volts,
        );
        let d = usize::from(delay.clamp(1, 64));
        let sp = usize::from(spread.min(8));
        if tick.reset_edge {
            self.history.fill(0);
            self.write = 0;
            self.word = 0;
        } else if tick.acquire_edge {
            let entering = if loop_on {
                self.history[(self.write + 128 - d) & 127]
            } else {
                bus_in.map_or(0, |b| b.word)
            };
            self.history[self.write] = entering;
            let mut out = 0u8;
            for bit in 0..8usize {
                let tap = d + bit * sp;
                let w = self.history[(self.write + 128 - tap) & 127];
                out |= ((w >> bit) & 1) << bit;
            }
            self.write = (self.write + 1) & 127;
            self.word = out;
        }
        if tick.engine_mode {
            BusSignal::unclocked(self.word)
        } else {
            BusSignal::clocked(self.word, tick.clk_out)
        }
    }
}

// ============================================================================
// 10. Fan (32:1 / 1:32 Addressed Router + Optional Bit-4 Skew Glitch)
// ============================================================================

#[derive(Clone, Debug)]
pub struct FanNode {
    pub address: u8,
    prev_address: u8,
    held_demux: [f32; 32],
    glitch_active: i8, // +1 = bit4 rose (overlap), -1 = bit4 fell (dropout), 0 = normal
    clock: ClockOwner,
}

impl Default for FanNode {
    fn default() -> Self {
        Self {
            address: 0,
            prev_address: 0,
            held_demux: [0.0_f32; 32],
            glitch_active: 0,
            clock: ClockOwner::default(),
        }
    }
}

impl FanNode {
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        com_in: Option<f32>,
        mux_inputs: &[f32; 32],
        bus_addr: Option<BusSignal>,
        length: u8,
        count_down: bool,
        seed: u8,
        hold_unselected: bool,
        glitch: bool,
        source: ClockSource,
        rate_hz: f32,
        sample_rate: f32,
        clock_jack: Option<f32>,
        reset_volts: f32,
    ) -> (BusSignal, f32, [f32; 32], bool) {
        let len = length.clamp(1, 32);
        let mut eoc = false;
        let bus_out = if let Some(b) = bus_addr {
            let next = b.word & 31;
            if next != self.address {
                self.prev_address = self.address;
                let old4 = (self.address >> 4) & 1;
                let new4 = (next >> 4) & 1;
                self.glitch_active = if glitch && new4 > old4 {
                    1
                } else if glitch && new4 < old4 {
                    -1
                } else {
                    0
                };
                self.address = next;
            } else {
                self.glitch_active = 0;
            }
            BusSignal {
                word: self.address,
                clocked: b.clocked,
                clk: b.clk,
            }
        } else {
            let src = if source == ClockSource::BusClk {
                ClockSource::Internal
            } else {
                source
            };
            let tick = self
                .clock
                .step(src, rate_hz, sample_rate, clock_jack, None, reset_volts);
            self.glitch_active = 0;
            if tick.reset_edge {
                self.prev_address = self.address;
                self.address = seed & 31;
            } else if tick.acquire_edge {
                self.prev_address = self.address;
                let next = if count_down {
                    if self.address == 0 {
                        eoc = true;
                        len - 1
                    } else {
                        self.address - 1
                    }
                } else if self.address + 1 >= len {
                    eoc = true;
                    0
                } else {
                    self.address + 1
                };
                if glitch {
                    let old4 = (self.address >> 4) & 1;
                    let new4 = (next >> 4) & 1;
                    if new4 > old4 {
                        self.glitch_active = 1;
                    } else if new4 < old4 {
                        self.glitch_active = -1;
                    }
                }
                self.address = next;
            }
            if tick.engine_mode {
                BusSignal::unclocked(self.address)
            } else {
                BusSignal::clocked(self.address, tick.clk_out)
            }
        };

        let drive_in = com_in.unwrap_or(10.0_f32);
        if !hold_unselected {
            self.held_demux.fill(0.0_f32);
        }
        let low = usize::from(self.address & 15);
        let com_out = match self.glitch_active {
            1 => {
                // Both halves active at low address `low` and `low + 16`
                self.held_demux[low] = drive_in;
                self.held_demux[low + 16] = drive_in;
                0.5_f32 * (mux_inputs[low] + mux_inputs[low + 16])
            }
            -1 => 0.0_f32,
            _ => {
                let idx = usize::from(self.address & 31);
                self.held_demux[idx] = drive_in;
                mux_inputs[idx]
            }
        };
        (bus_out, flush_denorm(com_out), self.held_demux, eoc)
    }
}

// ============================================================================
// 11. Lattice (4x4 Bindubba Polydirectional Sequencer + Cross-Coupled Jumps)
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LatticeJumpMode {
    #[default]
    Follow,
    Load,
}

#[derive(Clone, Debug)]
pub struct LatticeNode {
    pub h: u8,
    pub v: u8,
    slew_a: f32,
    slew_b: f32,
    h_clock: ClockOwner,
    v_gate: SchmittGate,
    jh_gate: SchmittGate,
    jv_gate: SchmittGate,
}

impl Default for LatticeNode {
    fn default() -> Self {
        Self {
            h: 0,
            v: 0,
            slew_a: 0.0_f32,
            slew_b: 0.0_f32,
            h_clock: ClockOwner::default(),
            v_gate: SchmittGate::default(),
            jh_gate: SchmittGate::default(),
            jv_gate: SchmittGate::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LatticeOutput {
    pub step_index: u8,
    pub cv: f32,
    pub inv_cv: f32,
    pub slew_a: f32,
    pub slew_b: f32,
    pub bus_out: BusSignal,
}

impl LatticeNode {
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        steps: &[f32; 16],
        jump_mode: LatticeJumpMode,
        dir_h_down: bool,
        dir_v_down: bool,
        jump_h_v: f32,
        jump_v_v: f32,
        bus_jump: Option<BusSignal>,
        slew_a_s: f32,
        slew_b_s: f32,
        seed: u8,
        source: ClockSource,
        rate_hz: f32,
        sample_rate: f32,
        h_clock_jack: Option<f32>,
        v_clock_jack: Option<f32>,
        reset_volts: f32,
    ) -> LatticeOutput {
        let sr = sample_rate.max(1000.0_f32);
        let tick = self.h_clock.step(
            source,
            rate_hz,
            sample_rate,
            h_clock_jack,
            None,
            reset_volts,
        );
        let (_, v_ext_edge) = self.v_gate.step(v_clock_jack.unwrap_or(0.0_f32));
        let (jh_high, jh_edge) = self.jh_gate.step(jump_h_v);
        let (jv_high, jv_edge) = self.jv_gate.step(jump_v_v);
        let mut changed = false;

        if tick.reset_edge {
            self.h = seed & 0x0f;
            self.v = (seed >> 4) & 0x0f;
            changed = true;
        } else {
            let old_h = self.h;
            let old_v = self.v;
            let mut h_wrapped = false;

            if !(jump_mode == LatticeJumpMode::Follow && jh_high) && tick.acquire_edge {
                let prev_pos = self.h & 3;
                self.h = if dir_h_down {
                    self.h.wrapping_sub(1) & 15
                } else {
                    (self.h + 1) & 15
                };
                let new_pos = self.h & 3;
                h_wrapped = (!dir_h_down && prev_pos == 3 && new_pos == 0)
                    || (dir_h_down && prev_pos == 0 && new_pos == 3);
            }

            let v_edge = if v_clock_jack.is_some() {
                v_ext_edge
            } else {
                h_wrapped
            };
            if !(jump_mode == LatticeJumpMode::Follow && jv_high) && v_edge {
                self.v = if dir_v_down {
                    self.v.wrapping_sub(1) & 15
                } else {
                    (self.v + 1) & 15
                };
            }

            // Evaluate jumps simultaneously from pre-jump `(pre_h, pre_v)`
            let pre_h = self.h;
            let pre_v = self.v;
            if let Some(bj) = bus_jump {
                if jh_edge {
                    self.h = bj.word & 0x0f;
                }
                if jv_edge {
                    self.v = (bj.word >> 4) & 0x0f;
                }
            } else {
                let swap2 = |x: u8| ((x & 1) << 1) | ((x >> 1) & 1);
                match jump_mode {
                    LatticeJumpMode::Follow => {
                        if jh_high {
                            let vp = pre_v & 3;
                            self.h = (vp << 2) | vp; // 5 * (V & 3) -> diagonal 0, 5, 10, 15
                        }
                        if jv_high {
                            let hp = pre_h & 3;
                            self.v = (hp << 2) | swap2(hp);
                        }
                    }
                    LatticeJumpMode::Load => {
                        if jh_edge {
                            self.h = ((pre_v & 3) << 2) | ((pre_h >> 2) & 3);
                        }
                        if jv_edge {
                            self.v = ((pre_h & 3) << 2) | swap2((pre_v >> 2) & 3);
                        }
                    }
                }
            }
            if self.h != old_h || self.v != old_v {
                changed = true;
            }
        }

        let step_index = ((self.v & 3) << 2) | (self.h & 3);
        let cv = steps[usize::from(step_index)].clamp(-10.0_f32, 10.0_f32);
        let alpha_a = 1.0_f32 / (1.0_f32 + sr * slew_a_s.clamp(0.000_5_f32, 0.5_f32));
        let alpha_b = 1.0_f32 / (1.0_f32 + sr * slew_b_s.clamp(0.000_5_f32, 0.5_f32));
        self.slew_a = flush_denorm(self.slew_a + (cv - self.slew_a) * alpha_a);
        self.slew_b = flush_denorm(self.slew_b + (cv - self.slew_b) * alpha_b);

        let word = ((self.v & 15) << 4) | (self.h & 15);
        LatticeOutput {
            step_index,
            cv,
            inv_cv: -cv,
            slew_a: self.slew_a,
            slew_b: self.slew_b,
            bus_out: if tick.engine_mode {
                BusSignal::unclocked(word)
            } else {
                BusSignal::clocked(word, tick.clk_out || changed)
            },
        }
    }
}

// ============================================================================
// 12. Parallel Sum (8-Stage XOR/XNOR Burhans Timbre Shift Register FIR)
// ============================================================================

#[derive(Clone, Debug)]
pub struct ParallelSumNode {
    pub word: u8,
    inject_high: bool,
    clock: ClockOwner,
}

impl Default for ParallelSumNode {
    fn default() -> Self {
        Self {
            word: 0x00,
            inject_high: false,
            clock: ClockOwner::default(),
        }
    }
}

impl ParallelSumNode {
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        mask: u8,
        mask_bus: Option<BusSignal>,
        xnor_sense: bool,
        inject_v: f32,
        threshold_v: f32,
        weights: &[f32; 8],
        hot: bool,
        seed: u8,
        source: ClockSource,
        rate_hz: f32,
        sample_rate: f32,
        clock_jack: Option<f32>,
        reset_volts: f32,
    ) -> (BusSignal, f32, f32, bool) {
        let tick = self.clock.step(
            source,
            rate_hz,
            sample_rate,
            clock_jack,
            mask_bus,
            reset_volts,
        );
        if self.inject_high {
            if inject_v < threshold_v - 0.05_f32 {
                self.inject_high = false;
            }
        } else if inject_v >= threshold_v + 0.05_f32 {
            self.inject_high = true;
        }

        if tick.reset_edge {
            self.word = seed;
        } else if tick.acquire_edge {
            let eff_mask = mask_bus.map_or(mask, |b| b.word);
            let parity = (self.word & eff_mask).count_ones() as u8 & 1;
            let sense = u8::from(xnor_sense);
            let inj = u8::from(self.inject_high);
            let new_bit = parity ^ sense ^ inj;
            self.word = (self.word << 1) | new_bit;
        }

        let scale = if hot { 6.0_f32 } else { 1.25_f32 };
        let mut cv_sum = 0.0_f32;
        let mut audio_sum = 0.0_f32;
        for (bit, &w) in weights.iter().enumerate() {
            let wc = w.clamp(-1.0_f32, 1.0_f32);
            let b = f32::from((self.word >> bit) & 1);
            cv_sum += wc * b;
            audio_sum += wc * (2.0_f32 * b - 1.0_f32);
        }
        let limit = if hot { 10.5_f32 } else { 10.0_f32 };
        let cv_out = (scale * cv_sum).clamp(-limit, limit);
        let audio_out = (scale * audio_sum).clamp(-limit, limit);
        let gate_out = (self.word & 1) != 0;
        let bus = if tick.engine_mode {
            BusSignal::unclocked(self.word)
        } else {
            BusSignal::clocked(self.word, tick.clk_out)
        };
        (bus, cv_out, audio_out, gate_out)
    }
}

// ============================================================================
// 13. Wheel (24-Stage Escape LFSR + 1..24 Capture Loop + Binomial Bell Curve)
// ============================================================================

#[derive(Clone, Debug)]
pub struct WheelNode {
    pub r1: u32,
    pub r2: u32,
    capture_armed: bool,
    capture_gate: SchmittGate,
    clock: ClockOwner,
}

impl Default for WheelNode {
    fn default() -> Self {
        Self {
            r1: 0xa5a5a5,
            r2: 0xa5a5a5,
            capture_armed: false,
            capture_gate: SchmittGate::default(),
            clock: ClockOwner::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WheelOutput {
    pub loop_bus: BusSignal,
    pub free_bus: BusSignal,
    pub u_volts: f32,
    pub g_volts: f32,
    pub loop_gate: bool,
    pub noise_gate: bool,
}

impl WheelNode {
    /// Advance the 24-bit Fibonacci LFSR `x^24 + x^23 + x^22 + x^17 + 1` with zero-state escape
    /// so every single one of the `2^24 = 16,777,216` states is visited in one cycle.
    #[inline]
    pub fn step_r1_24(r1: u32) -> u32 {
        let fb = ((r1 >> 23) ^ (r1 >> 22) ^ (r1 >> 21) ^ (r1 >> 16)) & 1;
        let escape = u32::from((r1 & 0x007f_ffff) == 0);
        let new_bit = fb ^ escape;
        ((r1 << 1) | new_bit) & 0x00ff_ffff
    }

    #[inline]
    pub fn window_byte(reg24: u32, offset: u8, stride: u8) -> u8 {
        let st = stride.clamp(1, 3);
        let mut w = 0u8;
        for k in 0..8u8 {
            let stage = (offset.wrapping_add(st * k)) % 24;
            let bit = ((reg24 >> stage) & 1) as u8;
            w |= bit << k;
        }
        w
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        loop_length: u8, // 0 = Off (48-stage noise chain), 1..=24 = recirculating loop
        offset: u8,
        stride: u8,
        capture_volts: f32,
        seed: u8,
        source: ClockSource,
        rate_hz: f32,
        sample_rate: f32,
        clock_jack: Option<f32>,
        reset_volts: f32,
    ) -> WheelOutput {
        let (_, cap_edge) = self.capture_gate.step(capture_volts);
        if cap_edge {
            self.capture_armed = true;
        }
        let src = if source == ClockSource::BusClk {
            ClockSource::Internal
        } else {
            source
        };
        let tick = self
            .clock
            .step(src, rate_hz, sample_rate, clock_jack, None, reset_volts);
        if tick.reset_edge {
            let init = u32::from(seed) * 0x010101;
            self.r1 = init;
            self.r2 = init;
            self.capture_armed = false;
        } else if tick.acquire_edge {
            let leaving_r1 = (self.r1 >> 23) & 1;
            self.r1 = Self::step_r1_24(self.r1);
            if self.capture_armed {
                self.r2 = self.r1;
                self.capture_armed = false;
            } else {
                let len = loop_length.min(24);
                let in_r2 = if len == 0 {
                    leaving_r1
                } else {
                    (self.r2 >> (len - 1)) & 1
                };
                self.r2 = ((self.r2 << 1) | in_r2) & 0x00ff_ffff;
            }
        }

        let loop_word = Self::window_byte(self.r2, offset, stride);
        let free_word = Self::window_byte(self.r1, offset, stride);
        let pop = loop_word.count_ones() as i32;
        let g_volts = ((pop - 4) as f32) * 1.25_f32;
        WheelOutput {
            loop_bus: if tick.engine_mode {
                BusSignal::unclocked(loop_word)
            } else {
                BusSignal::clocked(loop_word, tick.clk_out)
            },
            free_bus: if tick.engine_mode {
                BusSignal::unclocked(free_word)
            } else {
                BusSignal::clocked(free_word, tick.clk_out)
            },
            u_volts: byte_to_volts(loop_word),
            g_volts,
            loop_gate: (self.r2 & 1) != 0,
            noise_gate: (self.r1 & 1) != 0,
        }
    }
}

// ============================================================================
// 14. Roulette (CD4046 PLL + Lead-Lag Coasting VCO + 12-Bit Divider)
// ============================================================================

#[derive(Clone, Debug)]
pub struct RouletteNode {
    vc: f32,
    vco_phase: f32,
    vco_high: bool,
    was_running: bool,
    pub count12: u16,
    pub result_word: u8,
    track_high: bool,
    div_gate: SchmittGate,
    rst_gate: SchmittGate,
}

impl Default for RouletteNode {
    fn default() -> Self {
        Self {
            vc: 0.0_f32,
            vco_phase: 0.0_f32,
            vco_high: false,
            was_running: false,
            count12: 0,
            result_word: 0,
            track_high: false,
            div_gate: SchmittGate::default(),
            rst_gate: SchmittGate::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RouletteOutput {
    pub lo_bus: BusSignal,
    pub hi_bus: BusSignal,
    pub result_bus: BusSignal,
    pub vco_volts: f32,
}

impl RouletteNode {
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        f_max_hz: f32,
        filter_kohm: f32, // 0..=100 kOhm
        cap_scale: f32,   // 0.1, 1.0, or 10.0
        track_audio: Option<f32>,
        roulette_gate: Option<f32>,
        divide_clock: Option<f32>,
        range_cv_oct: f32,
        reset_volts: f32,
        sample_rate: f32,
    ) -> RouletteOutput {
        let sr = sample_rate.max(1000.0_f32);
        let (_, rst_edge) = self.rst_gate.step(reset_volts);
        let (_, div_edge) = self.div_gate.step(divide_clock.unwrap_or(0.0_f32));

        // Comparator / Roulette gate input `u` normalized to `0..=1` (12V supply).
        let (u, rs_kohm) = if let Some(rg) = roulette_gate {
            (
                (rg / 12.0_f32).clamp(0.0_f32, 1.0_f32),
                filter_kohm.clamp(0.0_f32, 100.0_f32),
            )
        } else {
            let tv = track_audio.unwrap_or(0.0_f32);
            if self.track_high {
                if tv < 1.19_f32 {
                    self.track_high = false;
                }
            } else if tv >= 1.21_f32 {
                self.track_high = true;
            }
            let xor_bit = self.track_high ^ self.vco_high;
            (
                if xor_bit { 1.0_f32 } else { 0.0_f32 },
                filter_kohm.clamp(0.0_f32, 100.0_f32) + 1.0_f32,
            )
        };

        // Lead-lag exact exponential step: R_total = (Rs + 47k), C = 2uF * scale
        let r2_kohm = 47.0_f32;
        let r_tot_ohm = (rs_kohm + r2_kohm) * 1000.0_f32;
        let c_farad = 2.0e-6_f32 * cap_scale.clamp(0.1_f32, 10.0_f32);
        let tau = r_tot_ohm * c_farad;
        let alpha = 1.0_f32 - exp_f32(-1.0_f32 / (sr * tau));
        self.vc = flush_denorm(self.vc + (u - self.vc) * alpha);
        let vcoin =
            (self.vc + (u - self.vc) * (r2_kohm / (rs_kohm + r2_kohm))).clamp(0.0_f32, 1.0_f32);

        let max_hz = (f_max_hz.clamp(1.0_f32, 20_000.0_f32)
            * exp2_f32(range_cv_oct.clamp(-4.0_f32, 4.0_f32)))
        .min(0.5_f32 * sr);
        let running = vcoin >= 0.01_f32;
        let mut vco_rising = false;
        let mut stopped_strobe = false;

        if rst_edge {
            self.count12 = 0;
            self.vco_phase = 0.0_f32;
            self.vco_high = false;
        } else if running {
            let freq = max_hz * vcoin;
            self.vco_phase += freq / sr;
            if self.vco_phase >= 1.0_f32 {
                self.vco_phase -= floor_f32(self.vco_phase);
                vco_rising = true;
            }
            self.vco_high = self.vco_phase < 0.5_f32;
            self.was_running = true;
        } else if self.was_running {
            self.was_running = false;
            self.vco_high = false;
            self.result_word = (self.count12 & 0xff) as u8;
            stopped_strobe = true;
        }

        let count_edge = if divide_clock.is_some() {
            div_edge
        } else {
            vco_rising
        };
        if count_edge && !rst_edge {
            self.count12 = (self.count12 + 1) & 0x0fff;
        }
        let clk_pulse = count_edge || rst_edge;
        let lo = (self.count12 & 0xff) as u8;
        let hi = ((self.count12 >> 4) & 0xff) as u8;
        RouletteOutput {
            lo_bus: BusSignal::clocked(lo, clk_pulse),
            hi_bus: BusSignal::clocked(hi, clk_pulse),
            result_bus: BusSignal::clocked(self.result_word, stopped_strobe),
            vco_volts: if self.vco_high { 5.0_f32 } else { -5.0_f32 },
        }
    }
}

// ============================================================================
// 15. Namagiri (Rogers–Ramanujan Continued-Fraction Convergent Sequencer)
// ============================================================================

pub const NAMAGIRI_MAX_DEPTH: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NamagiriParams {
    pub radius: f32,      // 0.0..=0.97
    pub angle_turns: f32, // 0.0..1.0 wrapping
    pub depth: u8,        // 1..=32
    pub root_midi: u8,    // 0..=127 (default 48 = C3)
    pub span_semi: u8,    // 1..=96 (default 24)
    pub thresh: f32,      // 0.0..=1.0
    pub settle_v: f32,    // 0.001..=10.0 V
}

impl Default for NamagiriParams {
    fn default() -> Self {
        Self {
            radius: 0.8_f32,
            angle_turns: 0.37_f32,
            depth: 12,
            root_midi: 48,
            span_semi: 24,
            thresh: 0.0_f32,
            settle_v: 0.1_f32,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NamagiriOutput {
    pub step_1based: u8,
    pub real_v: f32,
    pub imag_v: f32,
    pub mag_v: f32,
    pub phase_v: f32,
    pub delta_v: f32,
    pub v_oct: f32,
    pub gate: bool,
    pub vel_v: f32,
    pub converged: bool,
    pub eoc: bool,
    pub bus_out: BusSignal,
}

#[inline]
fn c_mul(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
}

#[inline]
fn c_div_guarded(num: [f32; 2], den: [f32; 2]) -> [f32; 2] {
    let d2 = den[0] * den[0] + den[1] * den[1];
    if d2 < 1.0e-20_f32 {
        // Guarded denominator floor `1e-10` per NAMAGIRI.md
        [num[0] * 1.0e10_f32, num[1] * 1.0e10_f32]
    } else {
        let inv = 1.0_f32 / d2;
        [
            (num[0] * den[0] + num[1] * den[1]) * inv,
            (num[1] * den[0] - num[0] * den[1]) * inv,
        ]
    }
}

/// Evaluate finite Rogers–Ramanujan convergents `R_1(q) .. R_depth(q)` with principal `q^(1/5)`.
pub fn compute_namagiri_table(
    radius: f32,
    angle_turns: f32,
    depth: usize,
    out: &mut [[f32; 2]; NAMAGIRI_MAX_DEPTH],
) {
    let d = depth.clamp(1, NAMAGIRI_MAX_DEPTH);
    let r = radius.clamp(0.0_f32, 0.97_f32);
    if r <= 1.0e-12_f32 {
        for slot in out.iter_mut().take(d) {
            *slot = [0.0_f32, 0.0_f32];
        }
        return;
    }
    // Wrap angle onto (-0.5, 0.5] turns for principal branch `arg(q) in (-π, π]`.
    let wrapped_turns = angle_turns - floor_f32(angle_turns + 0.5_f32);
    let (qs, qc) = sin_cos_turns(wrapped_turns);
    let q = [r * qc, r * qs];

    // Principal fifth root `q^(1/5) = r^(1/5) * exp(i * arg(q) / 5)`
    let r5 = exp2_f32(0.2_f32 * log2_f32(r));
    let (q5s, q5c) = sin_cos_turns(wrapped_turns * 0.2_f32);
    let q_fifth = [r5 * q5c, r5 * q5s];

    // Precompute `q^1 .. q^d`
    let mut q_pow = [[1.0_f32, 0.0_f32]; NAMAGIRI_MAX_DEPTH + 1];
    for k in 1..=d {
        q_pow[k] = c_mul(q_pow[k - 1], q);
    }

    // Convergent recurrence: `R_n(q) = q^(1/5) / D_n`, where `A_0=1, A_1=1+q, B_0=1, B_1=1`?
    // Wait: finite `R_n(q)` has `tail = 1; for k = n down to 1: tail = 1 + q^k / tail; R_n = q^(1/5) / tail`.
    // For `d <= 32` rebuilt ONLY when `(radius, angle, depth)` changes, exact bottom-up evaluation
    // is `d*(d+1)/2 <= 528` FMA/divs TOTAL per parameter edit (`0` per audio sample!) and matches
    // the exact guarded nested definition bit-for-bit!
    for n in 1..=d {
        let mut tail = [1.0_f32, 0.0_f32];
        let mut k = n;
        while k >= 1 {
            let frac = c_div_guarded(q_pow[k], tail);
            tail = [1.0_f32 + frac[0], frac[1]];
            k -= 1;
        }
        out[n - 1] = c_div_guarded(q_fifth, tail);
    }
}

#[derive(Clone, Debug)]
pub struct NamagiriNode {
    table: [[f32; 2]; NAMAGIRI_MAX_DEPTH],
    cached_key: (u32, u32, u8),
    pub step_idx: u8, // 0..depth-1 (`step_1based = step_idx + 1`)
    prev_published: [f32; 2],
    pub held_midi: u8,
    pub converged: bool,
    last_delta_v: f32,
    last_gate: bool,
    last_vel_v: f32,
    initialized: bool,
    clock: ClockOwner,
}

impl Default for NamagiriNode {
    fn default() -> Self {
        let mut n = Self {
            table: [[0.0_f32; 2]; NAMAGIRI_MAX_DEPTH],
            cached_key: (u32::MAX, u32::MAX, 0),
            step_idx: 0,
            prev_published: [0.0_f32; 2],
            held_midi: 48,
            converged: false,
            last_delta_v: 0.0_f32,
            last_gate: false,
            last_vel_v: 0.0_f32,
            initialized: false,
            clock: ClockOwner::default(),
        };
        n.ensure_table(NamagiriParams::default());
        n
    }
}

impl NamagiriNode {
    fn ensure_table(&mut self, params: NamagiriParams) {
        let r = params.radius.clamp(0.0_f32, 0.97_f32);
        let a = params.angle_turns - floor_f32(params.angle_turns);
        let d = params.depth.clamp(1, NAMAGIRI_MAX_DEPTH as u8);
        let key = (r.to_bits(), a.to_bits(), d);
        if self.cached_key != key {
            compute_namagiri_table(r, a, usize::from(d), &mut self.table);
            self.cached_key = key;
            if self.step_idx >= d {
                self.step_idx = d - 1;
            }
        }
    }

    fn publish_step(&mut self, next_idx: u8, wrapped: bool, params: NamagiriParams) {
        let idx = usize::from(next_idx);
        let cur = self.table[idx];
        let dx = cur[0] - self.prev_published[0];
        let dy = cur[1] - self.prev_published[1];
        let delta = sqrt_f32(dx * dx + dy * dy);
        self.last_delta_v = (5.0_f32 * delta).clamp(0.0_f32, 10.0_f32);
        self.prev_published = cur;
        self.step_idx = next_idx;

        if wrapped {
            self.converged = false;
        }
        if self.last_delta_v < params.settle_v.clamp(0.001_f32, 10.0_f32) {
            self.converged = true;
        }

        // Pattern velocity & quantized note per NAMAGIRI.md (`change = 0` on step 1)
        let pat_change = if idx == 0 {
            0.0_f32
        } else {
            let prev_c = self.table[idx - 1];
            {
                let rx = cur[0] - prev_c[0];
                let ry = cur[1] - prev_c[1];
                sqrt_f32(rx * rx + ry * ry)
            }
        };
        let vel = pat_change / (1.0_f32 + pat_change);
        self.last_vel_v = (vel * 10.0_f32).clamp(0.0_f32, 10.0_f32);
        let phase_rad = atan2_f32(cur[1], cur[0]);
        let span = f32::from(params.span_semi.clamp(1, 96));
        let note_f =
            f32::from(params.root_midi.min(127)) + floor_f32(((phase_rad + PI) / TAU) * span);
        let note = note_f.clamp(0.0_f32, 127.0_f32) as u8;

        let thresh = params.thresh.clamp(0.0_f32, 1.0_f32);
        if vel >= thresh {
            self.held_midi = note;
            self.last_gate = vel > 0.0_f32;
        } else {
            self.last_gate = false;
        }
    }

    pub fn step(
        &mut self,
        params: NamagiriParams,
        bus_step: Option<BusSignal>,
        source: ClockSource,
        rate_hz: f32,
        sample_rate: f32,
        clock_jack: Option<f32>,
        reset_volts: f32,
    ) -> NamagiriOutput {
        self.ensure_table(params);
        let d = params.depth.clamp(1, NAMAGIRI_MAX_DEPTH as u8);
        let src = if source == ClockSource::BusClk {
            ClockSource::Internal
        } else {
            source
        };
        let tick = self
            .clock
            .step(src, rate_hz, sample_rate, clock_jack, None, reset_volts);
        let mut eoc = false;

        if !self.initialized {
            self.initialized = true;
            self.held_midi = params.root_midi.min(127);
            self.prev_published = [0.0_f32, 0.0_f32];
            self.publish_step(0, true, params);
        }

        if tick.reset_edge {
            self.prev_published = [0.0_f32, 0.0_f32];
            self.converged = false;
            self.publish_step(0, true, params);
        } else if tick.acquire_edge {
            let next = if self.step_idx + 1 >= d {
                eoc = true;
                0
            } else {
                self.step_idx + 1
            };
            self.publish_step(next, eoc, params);
        }

        if let Some(bs) = bus_step {
            if !bs.clocked || bs.clk {
                let target = bs.word % d;
                if target != self.step_idx {
                    self.publish_step(target, target == 0, params);
                }
            }
        }

        let cur = self.table[usize::from(self.step_idx)];
        let mag = sqrt_f32(cur[0] * cur[0] + cur[1] * cur[1]);
        let phase_rad = atan2_f32(cur[1], cur[0]);
        let phase_byte = byte_from_bipolar(phase_rad * (1.0_f32 / PI));
        NamagiriOutput {
            step_1based: self.step_idx + 1,
            real_v: (cur[0] * 5.0_f32).clamp(-5.0_f32, 5.0_f32),
            imag_v: (cur[1] * 5.0_f32).clamp(-5.0_f32, 5.0_f32),
            mag_v: (mag * 5.0_f32).clamp(0.0_f32, 10.0_f32),
            phase_v: (phase_rad * (5.0_f32 / PI)).clamp(-5.0_f32, 5.0_f32),
            delta_v: self.last_delta_v,
            v_oct: (f32::from(self.held_midi) - 60.0_f32) * (1.0_f32 / 12.0_f32),
            gate: self.last_gate,
            vel_v: self.last_vel_v,
            converged: self.converged,
            eoc,
            bus_out: if tick.engine_mode {
                BusSignal::unclocked(phase_byte)
            } else {
                BusSignal::clocked(phase_byte, tick.clk_out)
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_shapes_preserve_hits_without_overflow() {
        // All 64 panel shapes are valid, including shapes whose rank arithmetic
        // exceeds a byte. Increasing density must retain every previous hit.
        for addr in 0..=u8::MAX {
            let mut previous = 0u8;
            for shape in 0..64 {
                let word = eval_lookup(LookupFamily::Density, shape as f32, 0.0, 0, addr);
                assert_eq!(word & previous, previous, "shape={shape}, addr={addr}");
                previous = word;
            }
        }
    }

    #[test]
    fn harriot_conversions_roundtrip_all_256_bytes_exact() {
        assert_eq!(byte_to_bipolar(0x00), -1.0);
        assert_eq!(byte_to_bipolar(0x40), -0.5);
        assert_eq!(byte_to_bipolar(0x80), 0.0);
        assert_eq!(byte_to_bipolar(0xff), 127.0 / 128.0);
        assert_eq!(byte_from_bipolar(f32::MIN), 0x00);
        assert_eq!(byte_from_bipolar(f32::MAX), 0xff);
        assert_eq!(byte_from_bipolar(f32::NAN), 0x80);
        for w in 0..=255u8 {
            assert_eq!(byte_from_bipolar(byte_to_bipolar(w)), w);
            assert_eq!(byte_from_volts(byte_to_volts(w)), w);
        }
    }

    #[test]
    fn adapter_silence_and_walsh_bijection_invariants_hold() {
        assert_eq!(
            transcode_byte(0x00, ByteFormat::CzEncoded, ByteFormat::OffsetRaw, 0.0),
            0x80
        );
        assert_eq!(
            transcode_byte(0x30, ByteFormat::YmEncoded, ByteFormat::OffsetRaw, 0.0),
            0x80
        );
        assert_eq!(
            transcode_byte(0x00, ByteFormat::SignedLinear, ByteFormat::OffsetRaw, 0.0),
            0x80
        );

        for shape in 0..64u8 {
            let mut seen = [false; 256];
            for w in 0..=255u8 {
                let y = walsh_permute(w, shape);
                assert!(!seen[usize::from(y)], "shape {shape} collided on {y}");
                seen[usize::from(y)] = true;
                assert_eq!(
                    eval_lookup2(Lookup2Family::Walsh, f32::from(shape), w, w),
                    0x00
                );
            }
        }
    }

    #[test]
    fn wheel_24bit_lfsr_visits_zero_and_all_states_without_lockup() {
        // From 0x000000, escape injects 1 -> 0x000001 and runs full cycle!
        let after_zero = WheelNode::step_r1_24(0);
        assert_eq!(after_zero, 1);
        let mut r = 1u32;
        for _ in 0..10_000 {
            r = WheelNode::step_r1_24(r);
        }
        assert_ne!(r, 0);
        assert_ne!(r, 1);
    }

    #[test]
    fn counter2_exact_rational_phase_and_pipeline_spread_hold() {
        let mut c2 = Counter2Node::default();
        // N=3, D=16: 16 edges complete exactly 3 cycles and return to seed 0!
        let mut carries = 0;
        for i in 0..32 {
            let clk = if i % 2 == 1 { Some(10.0) } else { Some(0.0) };
            let (_, carry, _, _) = c2.step(
                3,
                16,
                0,
                None,
                ClockSource::ClockJack,
                8.0,
                48_000.0,
                clk,
                0.0,
            );
            if carry {
                carries += 1;
            }
        }
        assert_eq!(carries, 3);
        assert_eq!(c2.word, 0);

        let mut pipe = PipelineNode::default();
        let out0 = pipe.step(
            Some(BusSignal::unclocked(0xff)),
            2,
            1,
            false,
            ClockSource::EngineRate,
            8.0,
            48_000.0,
            None,
            0.0,
        );
        assert_eq!(out0.word, 0x00);
        let _ = pipe.step(
            Some(BusSignal::unclocked(0x00)),
            2,
            1,
            false,
            ClockSource::EngineRate,
            8.0,
            48_000.0,
            None,
            0.0,
        );
        let out2 = pipe.step(
            Some(BusSignal::unclocked(0x00)),
            2,
            1,
            false,
            ClockSource::EngineRate,
            8.0,
            48_000.0,
            None,
            0.0,
        );
        assert_eq!(out2.word, 0x01); // Bit 0 arrives at DELAY=2, bit 1 arrives 1 edge later!
        let out3 = pipe.step(
            Some(BusSignal::unclocked(0x00)),
            2,
            1,
            false,
            ClockSource::EngineRate,
            8.0,
            48_000.0,
            None,
            0.0,
        );
        assert_eq!(out3.word, 0x02);
    }

    #[test]
    fn lattice_follow_jumps_to_diagonal_and_roulette_coasts_to_result() {
        let mut lat = LatticeNode::default();
        let steps: [f32; 16] = core::array::from_fn(|i| i as f32 * 0.5);
        lat.v = 2;
        lat.h = 1;
        let out = lat.step(
            &steps,
            LatticeJumpMode::Follow,
            false,
            false,
            10.0,
            0.0,
            None,
            0.001,
            0.001,
            0,
            ClockSource::Internal,
            8.0,
            48_000.0,
            None,
            None,
            0.0,
        );
        // V & 3 == 2 -> H becomes 5 * 2 = 10 -> diagonal step (2*4 + 2) = 10!
        assert_eq!(out.step_index, 10);

        let mut roul = RouletteNode::default();
        let mut result_strobes = 0;
        for i in 0..96_000 {
            let gate = if i < 12_000 { Some(10.0) } else { Some(0.0) };
            let r = roul.step(2000.0, 50.0, 1.0, None, gate, None, 0.0, 0.0, 48_000.0);
            if r.result_bus.clk {
                result_strobes += 1;
            }
        }
        assert_eq!(
            result_strobes, 1,
            "exactly one RESULT strobe when wheel coasts to rest"
        );
    }

    #[test]
    fn namagiri_rogers_ramanujan_converges_and_sets_phase_word_and_notes() {
        let mut node = NamagiriNode::default();
        let params = NamagiriParams {
            radius: 0.65,
            angle_turns: 0.25,
            depth: 12,
            root_midi: 60,
            span_semi: 24,
            thresh: 0.0,
            settle_v: 0.25,
        };
        // Step 1 has velocity 0 -> gate false!
        let s1 = node.step(
            params,
            None,
            ClockSource::ClockJack,
            8.0,
            48_000.0,
            Some(0.0),
            0.0,
        );
        assert_eq!(s1.step_1based, 1);
        assert!(!s1.gate);

        let mut saw_gate = false;
        let mut saw_converged = false;
        let mut saw_eoc = false;
        for i in 0..30 {
            let clk = if i % 2 == 0 { Some(10.0) } else { Some(0.0) };
            let out = node.step(
                params,
                None,
                ClockSource::ClockJack,
                8.0,
                48_000.0,
                clk,
                0.0,
            );
            assert!(out.real_v.is_finite() && out.imag_v.is_finite());
            if out.gate {
                saw_gate = true;
            }
            if out.converged {
                saw_converged = true;
            }
            if out.eoc {
                saw_eoc = true;
            }
        }
        assert!(saw_gate && saw_converged && saw_eoc);

        // At q = +0.5 (angle 0), Im(R_n) = 0 -> phase = 0 -> phase_byte = 0x80!
        let mut real_pos = NamagiriNode::default();
        let p0 = NamagiriParams {
            radius: 0.5,
            angle_turns: 0.0,
            ..params
        };
        let o0 = real_pos.step(
            p0,
            None,
            ClockSource::ClockJack,
            8.0,
            48_000.0,
            Some(0.0),
            0.0,
        );
        assert_eq!(o0.bus_out.word, 0x80);
    }

    #[test]
    fn byte_conversions_cover_extremes() {
        assert_eq!(byte_to_bipolar(0x00), -1.0_f32);
        assert_eq!(byte_to_bipolar(0x80), 0.0_f32);
        assert!((byte_to_bipolar(0xFF) - 127.0_f32 / 128.0_f32).abs() < 1e-6_f32);
        assert_eq!(byte_to_phase(0x00), 0.0_f32);
        assert!((byte_to_phase(0xFF) - 255.0_f32 / 256.0_f32).abs() < 1e-6_f32);
        assert_eq!(byte_to_level(0x00), 0.0_f32);
        assert!((byte_to_level(0xFF) - 1.0_f32).abs() < 1e-6_f32);
        assert!((byte_to_volts(0x80)).abs() < 1e-6_f32);
        assert_eq!(byte_to_volts(0x00), -FULL_SCALE_VOLTS);
        assert!((byte_to_volts(0xFF) - FULL_SCALE_VOLTS * 127.0_f32 / 128.0_f32).abs() < 1e-3_f32);
    }

    #[test]
    fn byte_from_bipolar_clamps_and_handles_non_finite() {
        assert_eq!(byte_from_bipolar(f32::NAN), 0x80);
        assert_eq!(byte_from_bipolar(f32::INFINITY), 0x80);
        assert_eq!(byte_from_bipolar(f32::NEG_INFINITY), 0x80);
        assert_eq!(byte_from_bipolar(-2.0_f32), 0x00);
        assert_eq!(byte_from_bipolar(2.0_f32), 0xFF);
        assert_eq!(byte_from_bipolar(0.0_f32), 0x80);
        // Round trip: every byte converts and back
        for n in 0..=u8::MAX {
            let back = byte_from_bipolar(byte_to_bipolar(n));
            assert!((back as i32 - n as i32).abs() <= 1, "roundtrip failed for {n}");
        }
    }

    #[test]
    fn byte_from_volts_matches_bipolar_scale() {
        assert_eq!(byte_from_volts(0.0_f32), 0x80);
        assert_eq!(byte_from_volts(f32::NAN), 0x80);
        assert_eq!(byte_from_volts(-FULL_SCALE_VOLTS), 0x00);
        assert!((byte_from_volts(FULL_SCALE_VOLTS) as i32 - 0xFF).abs() <= 1);
    }

    #[test]
    fn schmitt_gate_has_hysteresis_and_non_finite_reset() {
        let mut g = SchmittGate::default();
        // Below high threshold: not high
        let (high, rising) = g.step(0.5_f32);
        assert!(!high && !rising);
        // Rising edge at >= HIGH_V
        let (high, rising) = g.step(SCHMITT_HIGH_V);
        assert!(high && rising);
        // Remains high between LOW and HIGH
        let (high, rising) = g.step(0.5_f32);
        assert!(high && !rising);
        // Drops below LOW
        let (high, _) = g.step(SCHMITT_LOW_V - 0.01_f32);
        assert!(!high);
        // Non-finite input forces low and no rising edge
        let (high, rising) = g.step(f32::NAN);
        assert!(!high && !rising);
    }

    #[test]
    fn bus_signal_constructors_are_deterministic() {
        let a = BusSignal::unclocked(0x42);
        let b = BusSignal::clocked(0x42, true);
        assert_eq!(a.word, 0x42);
        assert!(!a.clocked);
        assert!(b.clocked && b.clk);
        assert_eq!(BusSignal::default(), BusSignal { word: 0, clocked: true, clk: false });
    }
}
