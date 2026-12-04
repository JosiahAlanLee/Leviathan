// The YM2414 ("OPZ" / Yamaha TX81Z / DX11) chip core is adapted from Aaron Giles's
// ymfm library (`src/ymfm.h`, `src/ymfm_fm.h`, `src/ymfm_fm.ipp`, `src/ymfm_opz.h`,
// and `src/ymfm_opz.cpp` at commit 81aec25ccbb98f4873a255f7551ac4dadac59b4a).
//
// BSD 3-Clause License
//
// Copyright (c) 2021, Aaron Giles
// All rights reserved.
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
//
// Register logic is adapted from pinned ymfm; executable sample parity has not
// been independently established. Fixed-frequency scaling deliberately differs
// from that revision by default; reference compatibility is separately selectable.
// Phase-step table: David Viens's analysis, reproduced in ymfm with permission.

//! Register-level Yamaha YM2414 ("OPZ" — Yamaha TX81Z, DX11, Korg Z3) 8-channel,
//! 4-operator, 8-waveform FM synthesis core, YM3012 floating-point DAC quantizer,
//! polyphase resampler, clean-room TX81Z preset bank, and compact per-lane `FM4`
//! voice driver (`#![no_std]`).

use leviathan_core::SoundLock;

use crate::dac::{decode_ym3012_word, encode_ym3012_word};
use crate::lock_param;
use crate::polyphase::{output_kernel, PHASES, TAPS};

/// Standard Yamaha TX81Z / DX11 master clock (`3.579545 MHz`).
pub const TX81Z_CLOCK_HZ: u32 = 3_579_545;

/// Default input clock prescaler (`2` master clocks per operator slot).
pub const DEFAULT_PRESCALE: u8 = 2;

/// Hardware FM channels per YM2414 IC.
pub const CHANNEL_COUNT: usize = 8;

/// Operators per FM channel (`O1/M1`, `O2/C1`, `O3/M2`, `O4/C2`).
pub const OPS_PER_CHANNEL: usize = 4;

/// Total FM operators per YM2414 IC (`8 * 4 = 32`).
pub const OPERATOR_COUNT: usize = CHANNEL_COUNT * OPS_PER_CHANNEL;

/// Selectable operator waveforms on YM2414 (`W0..=W7`, corresponding to TX81Z `W1..=W8`).
pub const WAVEFORM_COUNT: usize = 8;

/// Bitmask covering all 8 hardware channels (`0xFF`).
pub const ALL_CHANNELS: u8 = ((1u16 << CHANNEL_COUNT) - 1) as u8;

/// Master clocks per native output sample at `DEFAULT_PRESCALE` (`32 * 2 = 64`).
pub const CLOCKS_PER_SAMPLE: u32 = (OPERATOR_COUNT as u32) * (DEFAULT_PRESCALE as u32);

/// Native YM2414 output sample rate at `3.579545 MHz` (`55_930.390625 Hz`).
pub const OPZ_SAMPLE_RATE_HZ: f32 = (TX81Z_CLOCK_HZ as f32) / (CLOCKS_PER_SAMPLE as f32);

/// Status flag bit set when Timer A overflows (`0x01`).
pub const STATUS_TIMERA: u8 = 0x01;

/// Status flag bit set when Timer B overflows (`0x02`).
pub const STATUS_TIMERB: u8 = 0x02;

/// Status flag bit returned while the write busy period is active (`0x80`).
pub const STATUS_BUSY: u8 = 0x80;

const REG_MODE: u16 = 0x14;
const REGISTERS_LEN: usize = 0x190;
const EG_CLOCK_DIVIDER: u32 = 3;
const EG_QUIET: u16 = 0x380;
const EG_REVERB_THRESHOLD: u16 = 0x0c0;
const WAVEFORM_LENGTH: usize = 1024;
const LFO_WAVEFORM_LENGTH: usize = 256;
const PHASE_STEP_DYNAMIC: u32 = 1;

const KEYON_NORMAL: u8 = 0;
const KEYON_CSM: u8 = 2;

// ============================================================================
// Static .rodata lookup tables (zero per-instance RAM footprint)
// ============================================================================

/// Quarter-wave 4.8 fixed-point logarithmic sine attenuation table (256 entries).
const SIN_TABLE: [u16; 256] = [
    0x859, 0x6c3, 0x607, 0x58b, 0x52e, 0x4e4, 0x4a6, 0x471, 0x443, 0x41a, 0x3f5, 0x3d3, 0x3b5,
    0x398, 0x37e, 0x365, 0x34e, 0x339, 0x324, 0x311, 0x2ff, 0x2ed, 0x2dc, 0x2cd, 0x2bd, 0x2af,
    0x2a0, 0x293, 0x286, 0x279, 0x26d, 0x261, 0x256, 0x24b, 0x240, 0x236, 0x22c, 0x222, 0x218,
    0x20f, 0x206, 0x1fd, 0x1f5, 0x1ec, 0x1e4, 0x1dc, 0x1d4, 0x1cd, 0x1c5, 0x1be, 0x1b7, 0x1b0,
    0x1a9, 0x1a2, 0x19b, 0x195, 0x18f, 0x188, 0x182, 0x17c, 0x177, 0x171, 0x16b, 0x166, 0x160,
    0x15b, 0x155, 0x150, 0x14b, 0x146, 0x141, 0x13c, 0x137, 0x133, 0x12e, 0x129, 0x125, 0x121,
    0x11c, 0x118, 0x114, 0x10f, 0x10b, 0x107, 0x103, 0x0ff, 0x0fb, 0x0f8, 0x0f4, 0x0f0, 0x0ec,
    0x0e9, 0x0e5, 0x0e2, 0x0de, 0x0db, 0x0d7, 0x0d4, 0x0d1, 0x0cd, 0x0ca, 0x0c7, 0x0c4, 0x0c1,
    0x0be, 0x0bb, 0x0b8, 0x0b5, 0x0b2, 0x0af, 0x0ac, 0x0a9, 0x0a7, 0x0a4, 0x0a1, 0x09f, 0x09c,
    0x099, 0x097, 0x094, 0x092, 0x08f, 0x08d, 0x08a, 0x088, 0x086, 0x083, 0x081, 0x07f, 0x07d,
    0x07a, 0x078, 0x076, 0x074, 0x072, 0x070, 0x06e, 0x06c, 0x06a, 0x068, 0x066, 0x064, 0x062,
    0x060, 0x05e, 0x05c, 0x05b, 0x059, 0x057, 0x055, 0x053, 0x052, 0x050, 0x04e, 0x04d, 0x04b,
    0x04a, 0x048, 0x046, 0x045, 0x043, 0x042, 0x040, 0x03f, 0x03e, 0x03c, 0x03b, 0x039, 0x038,
    0x037, 0x035, 0x034, 0x033, 0x031, 0x030, 0x02f, 0x02e, 0x02d, 0x02b, 0x02a, 0x029, 0x028,
    0x027, 0x026, 0x025, 0x024, 0x023, 0x022, 0x021, 0x020, 0x01f, 0x01e, 0x01d, 0x01c, 0x01b,
    0x01a, 0x019, 0x018, 0x017, 0x017, 0x016, 0x015, 0x014, 0x014, 0x013, 0x012, 0x011, 0x011,
    0x010, 0x00f, 0x00f, 0x00e, 0x00d, 0x00d, 0x00c, 0x00c, 0x00b, 0x00a, 0x00a, 0x009, 0x009,
    0x008, 0x008, 0x007, 0x007, 0x007, 0x006, 0x006, 0x005, 0x005, 0x005, 0x004, 0x004, 0x004,
    0x003, 0x003, 0x003, 0x002, 0x002, 0x002, 0x002, 0x001, 0x001, 0x001, 0x001, 0x001, 0x001,
    0x001, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000,
];

/// All 8 OPZ waveforms (`W0..=W7` = TX81Z `W1..=W8`), 1024 entries each (`16 KiB` `.rodata`).
static OPZ_WAVEFORMS: [[u16; WAVEFORM_LENGTH]; WAVEFORM_COUNT] = build_opz_waveforms();

const fn build_opz_waveforms() -> [[u16; WAVEFORM_LENGTH]; WAVEFORM_COUNT] {
    let mut w = [[0u16; WAVEFORM_LENGTH]; WAVEFORM_COUNT];
    let mut i = 0usize;
    while i < WAVEFORM_LENGTH {
        let idx = if (i & 0x100) != 0 { !i } else { i };
        let att = SIN_TABLE[idx & 0xff];
        let sign = ((i >> 9) & 1) as u16;
        w[0][i] = att | (sign << 15);
        i += 1;
    }
    let zeroval = w[0][0];
    let mut j = 0usize;
    while j < WAVEFORM_LENGTH {
        let sign = ((j >> 9) & 1) as u16;
        let doubled = 2 * (w[0][j] & 0x7fff);
        let clamped = if doubled < zeroval { doubled } else { zeroval };
        w[1][j] = clamped | (sign << 15);
        j += 1;
    }
    let mut k = 0usize;
    while k < WAVEFORM_LENGTH {
        let second_half = (k & 0x200) != 0;
        w[2][k] = if second_half { zeroval } else { w[0][k] };
        w[3][k] = if second_half { zeroval } else { w[1][k] };
        w[4][k] = if second_half { zeroval } else { w[0][k * 2] };
        w[5][k] = if second_half { zeroval } else { w[1][k * 2] };
        w[6][k] = if second_half { zeroval } else { w[0][(k * 2) & 0x1ff] };
        w[7][k] = if second_half { zeroval } else { w[1][(k * 2) & 0x1ff] };
        k += 1;
    }
    w
}

/// 10-bit base-2 power mantissa table with implicit `0x400` bit pre-shifted `<< 2`.
static POWER_TABLE: [u16; 256] = build_power_table();

const RAW_POWER_MANTISSAS: [u16; 256] = [
    0x3fa, 0x3f5, 0x3ef, 0x3ea, 0x3e4, 0x3df, 0x3da, 0x3d4, 0x3cf, 0x3c9, 0x3c4, 0x3bf, 0x3b9,
    0x3b4, 0x3ae, 0x3a9, 0x3a4, 0x39f, 0x399, 0x394, 0x38f, 0x38a, 0x384, 0x37f, 0x37a, 0x375,
    0x370, 0x36a, 0x365, 0x360, 0x35b, 0x356, 0x351, 0x34c, 0x347, 0x342, 0x33d, 0x338, 0x333,
    0x32e, 0x329, 0x324, 0x31f, 0x31a, 0x315, 0x310, 0x30b, 0x306, 0x302, 0x2fd, 0x2f8, 0x2f3,
    0x2ee, 0x2e9, 0x2e5, 0x2e0, 0x2db, 0x2d6, 0x2d2, 0x2cd, 0x2c8, 0x2c4, 0x2bf, 0x2ba, 0x2b5,
    0x2b1, 0x2ac, 0x2a8, 0x2a3, 0x29e, 0x29a, 0x295, 0x291, 0x28c, 0x288, 0x283, 0x27f, 0x27a,
    0x276, 0x271, 0x26d, 0x268, 0x264, 0x25f, 0x25b, 0x257, 0x252, 0x24e, 0x249, 0x245, 0x241,
    0x23c, 0x238, 0x234, 0x230, 0x22b, 0x227, 0x223, 0x21e, 0x21a, 0x216, 0x212, 0x20e, 0x209,
    0x205, 0x201, 0x1fd, 0x1f9, 0x1f5, 0x1f0, 0x1ec, 0x1e8, 0x1e4, 0x1e0, 0x1dc, 0x1d8, 0x1d4,
    0x1d0, 0x1cc, 0x1c8, 0x1c4, 0x1c0, 0x1bc, 0x1b8, 0x1b4, 0x1b0, 0x1ac, 0x1a8, 0x1a4, 0x1a0,
    0x19c, 0x199, 0x195, 0x191, 0x18d, 0x189, 0x185, 0x181, 0x17e, 0x17a, 0x176, 0x172, 0x16f,
    0x16b, 0x167, 0x163, 0x160, 0x15c, 0x158, 0x154, 0x151, 0x14d, 0x149, 0x146, 0x142, 0x13e,
    0x13b, 0x137, 0x134, 0x130, 0x12c, 0x129, 0x125, 0x122, 0x11e, 0x11b, 0x117, 0x114, 0x110,
    0x10c, 0x109, 0x106, 0x102, 0x0ff, 0x0fb, 0x0f8, 0x0f4, 0x0f1, 0x0ed, 0x0ea, 0x0e7, 0x0e3,
    0x0e0, 0x0dc, 0x0d9, 0x0d6, 0x0d2, 0x0cf, 0x0cc, 0x0c8, 0x0c5, 0x0c2, 0x0be, 0x0bb, 0x0b8,
    0x0b5, 0x0b1, 0x0ae, 0x0ab, 0x0a8, 0x0a4, 0x0a1, 0x09e, 0x09b, 0x098, 0x094, 0x091, 0x08e,
    0x08b, 0x088, 0x085, 0x082, 0x07e, 0x07b, 0x078, 0x075, 0x072, 0x06f, 0x06c, 0x069, 0x066,
    0x063, 0x060, 0x05d, 0x05a, 0x057, 0x054, 0x051, 0x04e, 0x04b, 0x048, 0x045, 0x042, 0x03f,
    0x03c, 0x039, 0x036, 0x033, 0x030, 0x02d, 0x02a, 0x028, 0x025, 0x022, 0x01f, 0x01c, 0x019,
    0x016, 0x014, 0x011, 0x00e, 0x00b, 0x008, 0x006, 0x003, 0x000,
];

const fn build_power_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0usize;
    while i < 256 {
        table[i] = (RAW_POWER_MANTISSAS[i] | 0x400) << 2;
        i += 1;
    }
    table
}

/// 6-bit ADSR rate increment nibbles (8 steps per rate).
static INCREMENT_TABLE: [u32; 64] = [
    0x00000000, 0x00000000, 0x10101010, 0x10101010,
    0x10101010, 0x10101010, 0x11101110, 0x11101110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x11111111, 0x21112111, 0x21212121, 0x22212221,
    0x22222222, 0x42224222, 0x42424242, 0x44424442,
    0x44444444, 0x84448444, 0x84848484, 0x88848884,
    0x88888888, 0x88888888, 0x88888888, 0x88888888,
];

/// Fine detune (`DT1`) phase step delta indexed by 5-bit keycode and `DT1 & 3`.
static DETUNE_ADJUSTMENT: [[u8; 4]; 32] = [
    [0, 0, 1, 2], [0, 0, 1, 2], [0, 0, 1, 2], [0, 0, 1, 2],
    [0, 1, 2, 2], [0, 1, 2, 3], [0, 1, 2, 3], [0, 1, 2, 3],
    [0, 1, 2, 4], [0, 1, 3, 4], [0, 1, 3, 4], [0, 1, 3, 5],
    [0, 2, 4, 5], [0, 2, 4, 6], [0, 2, 4, 6], [0, 2, 5, 7],
    [0, 2, 5, 8], [0, 3, 6, 8], [0, 3, 6, 9], [0, 3, 7, 10],
    [0, 4, 8, 11], [0, 4, 8, 12], [0, 4, 9, 13], [0, 5, 10, 14],
    [0, 5, 11, 16], [0, 6, 12, 17], [0, 6, 13, 19], [0, 7, 14, 20],
    [0, 8, 16, 22], [0, 8, 16, 22], [0, 8, 16, 22], [0, 8, 16, 22],
];

/// Coarse inharmonic detune (`DT2`) delta in `1/64` semitones (`0, +600, +781, +950` cents).
static DETUNE2_DELTA: [i32; 4] = [
    0,
    (600 * 64 + 50) / 100,
    (781 * 64 + 50) / 100,
    (950 * 64 + 50) / 100,
];

/// Hardware OPM/OPZ base phase-step table (`12 * 64 = 768` entries, octave 7).
static OPM_PHASE_STEP: [u32; 768] = [
    41568, 41600, 41632, 41664, 41696, 41728, 41760, 41792, 41856, 41888, 41920, 41952, 42016,
    42048, 42080, 42112, 42176, 42208, 42240, 42272, 42304, 42336, 42368, 42400, 42464, 42496,
    42528, 42560, 42624, 42656, 42688, 42720, 42784, 42816, 42848, 42880, 42912, 42944, 42976,
    43008, 43072, 43104, 43136, 43168, 43232, 43264, 43296, 43328, 43392, 43424, 43456, 43488,
    43552, 43584, 43616, 43648, 43712, 43744, 43776, 43808, 43872, 43904, 43936, 43968, 44032,
    44064, 44096, 44128, 44192, 44224, 44256, 44288, 44352, 44384, 44416, 44448, 44512, 44544,
    44576, 44608, 44672, 44704, 44736, 44768, 44832, 44864, 44896, 44928, 44992, 45024, 45056,
    45088, 45152, 45184, 45216, 45248, 45312, 45344, 45376, 45408, 45472, 45504, 45536, 45568,
    45632, 45664, 45728, 45760, 45792, 45824, 45888, 45920, 45984, 46016, 46048, 46080, 46144,
    46176, 46208, 46240, 46304, 46336, 46368, 46400, 46464, 46496, 46528, 46560, 46656, 46688,
    46720, 46752, 46816, 46848, 46880, 46912, 46976, 47008, 47072, 47104, 47136, 47168, 47232,
    47264, 47328, 47360, 47392, 47424, 47488, 47520, 47552, 47584, 47648, 47680, 47744, 47776,
    47808, 47840, 47904, 47936, 48032, 48064, 48096, 48128, 48192, 48224, 48288, 48320, 48384,
    48416, 48448, 48480, 48544, 48576, 48640, 48672, 48736, 48768, 48800, 48832, 48896, 48928,
    48992, 49024, 49088, 49120, 49152, 49184, 49248, 49280, 49344, 49376, 49440, 49472, 49504,
    49536, 49600, 49632, 49696, 49728, 49792, 49824, 49856, 49888, 49952, 49984, 50048, 50080,
    50144, 50176, 50208, 50240, 50304, 50336, 50400, 50432, 50496, 50528, 50560, 50592, 50656,
    50688, 50752, 50784, 50880, 50912, 50944, 50976, 51040, 51072, 51136, 51168, 51232, 51264,
    51328, 51360, 51424, 51456, 51488, 51520, 51616, 51648, 51680, 51712, 51776, 51808, 51872,
    51904, 51968, 52000, 52064, 52096, 52160, 52192, 52224, 52256, 52384, 52416, 52448, 52480,
    52544, 52576, 52640, 52672, 52736, 52768, 52832, 52864, 52928, 52960, 52992, 53024, 53120,
    53152, 53216, 53248, 53312, 53344, 53408, 53440, 53504, 53536, 53600, 53632, 53696, 53728,
    53792, 53824, 53920, 53952, 54016, 54048, 54112, 54144, 54208, 54240, 54304, 54336, 54400,
    54432, 54496, 54528, 54592, 54624, 54688, 54720, 54784, 54816, 54880, 54912, 54976, 55008,
    55072, 55104, 55168, 55200, 55264, 55296, 55360, 55392, 55488, 55520, 55584, 55616, 55680,
    55712, 55776, 55808, 55872, 55936, 55968, 56032, 56064, 56128, 56160, 56224, 56288, 56320,
    56384, 56416, 56480, 56512, 56576, 56608, 56672, 56736, 56768, 56832, 56864, 56928, 56960,
    57024, 57120, 57152, 57216, 57248, 57312, 57376, 57408, 57472, 57536, 57568, 57632, 57664,
    57728, 57792, 57824, 57888, 57952, 57984, 58048, 58080, 58144, 58208, 58240, 58304, 58368,
    58400, 58464, 58496, 58560, 58624, 58656, 58720, 58784, 58816, 58880, 58912, 58976, 59040,
    59072, 59136, 59200, 59232, 59296, 59328, 59392, 59456, 59488, 59552, 59648, 59680, 59744,
    59776, 59840, 59904, 59936, 60000, 60064, 60128, 60160, 60224, 60288, 60320, 60384, 60416,
    60512, 60544, 60608, 60640, 60704, 60768, 60800, 60864, 60928, 60992, 61024, 61088, 61152,
    61184, 61248, 61280, 61376, 61408, 61472, 61536, 61600, 61632, 61696, 61760, 61824, 61856,
    61920, 61984, 62048, 62080, 62144, 62208, 62272, 62304, 62368, 62432, 62496, 62528, 62592,
    62656, 62720, 62752, 62816, 62880, 62944, 62976, 63040, 63104, 63200, 63232, 63296, 63360,
    63424, 63456, 63520, 63584, 63648, 63680, 63744, 63808, 63872, 63904, 63968, 64032, 64096,
    64128, 64192, 64256, 64320, 64352, 64416, 64480, 64544, 64608, 64672, 64704, 64768, 64832,
    64896, 64928, 65024, 65056, 65120, 65184, 65248, 65312, 65376, 65408, 65504, 65536, 65600,
    65664, 65728, 65792, 65856, 65888, 65984, 66016, 66080, 66144, 66208, 66272, 66336, 66368,
    66464, 66496, 66560, 66624, 66688, 66752, 66816, 66848, 66944, 66976, 67040, 67104, 67168,
    67232, 67296, 67328, 67424, 67456, 67520, 67584, 67648, 67712, 67776, 67808, 67904, 67936,
    68000, 68064, 68128, 68192, 68256, 68288, 68384, 68448, 68512, 68544, 68640, 68672, 68736,
    68800, 68896, 68928, 68992, 69056, 69120, 69184, 69248, 69280, 69376, 69440, 69504, 69536,
    69632, 69664, 69728, 69792, 69920, 69952, 70016, 70080, 70144, 70208, 70272, 70304, 70400,
    70464, 70528, 70560, 70656, 70688, 70752, 70816, 70912, 70976, 71040, 71104, 71136, 71232,
    71264, 71360, 71424, 71488, 71552, 71616, 71648, 71744, 71776, 71872, 71968, 72032, 72096,
    72160, 72192, 72288, 72320, 72416, 72480, 72544, 72608, 72672, 72704, 72800, 72832, 72928,
    72992, 73056, 73120, 73184, 73216, 73312, 73344, 73440, 73504, 73568, 73632, 73696, 73728,
    73824, 73856, 73952, 74080, 74144, 74208, 74272, 74304, 74400, 74432, 74528, 74592, 74656,
    74720, 74784, 74816, 74912, 74944, 75040, 75136, 75200, 75264, 75328, 75360, 75456, 75488,
    75584, 75648, 75712, 75776, 75840, 75872, 75968, 76000, 76096, 76224, 76288, 76352, 76416,
    76448, 76544, 76576, 76672, 76736, 76800, 76864, 76928, 77024, 77120, 77152, 77248, 77344,
    77408, 77472, 77536, 77568, 77664, 77696, 77792, 77856, 77920, 77984, 78048, 78144, 78240,
    78272, 78368, 78464, 78528, 78592, 78656, 78688, 78784, 78816, 78912, 78976, 79040, 79104,
    79168, 79264, 79360, 79392, 79488, 79616, 79680, 79744, 79808, 79840, 79936, 79968, 80064,
    80128, 80192, 80256, 80320, 80416, 80512, 80544, 80640, 80768, 80832, 80896, 80960, 80992,
    81088, 81120, 81216, 81280, 81344, 81408, 81472, 81568, 81664, 81696, 81792, 81952, 82016,
    82080, 82144, 82176, 82272, 82304, 82400, 82464, 82528, 82592, 82656, 82752, 82848, 82880,
    82976,
];

const fn alg_entry(op2in: u16, op3in: u16, op4in: u16, op1out: u16, op2out: u16, op3out: u16) -> u16 {
    op2in | (op3in << 1) | ((op4in) << 4) | ((op1out) << 7) | ((op2out) << 8) | ((op3out) << 9)
}

/// 8 OPZ 4-operator routing bitmasks (`O1`, `O2`, `O3`, `O4` in synthesis order).
static ALGORITHM_OPS: [u16; 8] = [
    alg_entry(1, 2, 3, 0, 0, 0), // 0 (TX81Z Alg 1): O1 -> O2 -> O3 -> O4 -> out (O4)
    alg_entry(0, 5, 3, 0, 0, 0), // 1 (TX81Z Alg 2): (O1 + O2) -> O3 -> O4 -> out (O4)
    alg_entry(0, 2, 6, 0, 0, 0), // 2 (TX81Z Alg 3): (O1 + (O2 -> O3)) -> O4 -> out (O4)
    alg_entry(1, 0, 7, 0, 0, 0), // 3 (TX81Z Alg 4): ((O1 -> O2) + O3) -> O4 -> out (O4)
    alg_entry(1, 0, 3, 0, 1, 0), // 4 (TX81Z Alg 5): ((O1 -> O2) + (O3 -> O4)) -> out (O2+O4)
    alg_entry(1, 1, 1, 0, 1, 1), // 5 (TX81Z Alg 6): ((O1 -> O2) + (O1 -> O3) + (O1 -> O4)) -> out
    alg_entry(1, 0, 0, 0, 1, 1), // 6 (TX81Z Alg 7): ((O1 -> O2) + O3 + O4) -> out (O2+O3+O4)
    alg_entry(0, 0, 0, 1, 1, 1), // 7 (TX81Z Alg 8): (O1 + O2 + O3 + O4) -> out (O1+O2+O3+O4)
];

/// Static LFO waveforms 0..=2 (sawtooth, square, triangle); AM in low 8 bits,
/// signed PM in upper 8 bits (`int16_t` encoding matching `ymfm_opz.cpp`).
static LFO_STATIC_WAVEFORMS: [[i16; LFO_WAVEFORM_LENGTH]; 3] = build_lfo_waveforms();

const fn build_lfo_waveforms() -> [[i16; LFO_WAVEFORM_LENGTH]; 3] {
    let mut tables = [[0i16; LFO_WAVEFORM_LENGTH]; 3];
    let mut index = 0usize;
    while index < LFO_WAVEFORM_LENGTH {
        let idx8 = index as u8;
        let am0 = idx8 ^ 0xff;
        let pm0 = idx8;
        tables[0][index] = ((am0 as u16) | ((pm0 as u16) << 8)) as i16;

        let am1 = if (idx8 & 0x80) != 0 { 0u8 } else { 0xffu8 };
        let pm1 = am1 ^ 0x80;
        tables[1][index] = ((am1 as u16) | ((pm1 as u16) << 8)) as i16;

        let am2 = if (idx8 & 0x80) != 0 {
            idx8.wrapping_shl(1)
        } else {
            (idx8 ^ 0xff).wrapping_shl(1)
        };
        let pm2 = if (idx8 & 0x40) != 0 { am2 } else { !am2 };
        tables[2][index] = ((am2 as u16) | ((pm2 as u16) << 8)) as i16;

        index += 1;
    }
    tables
}

/// Gappy 4-bit OPM/OPZ note code (`0..=14`, skipping `3, 7, 11, 15`) per semitone.
static SEMITONE_TO_NOTE_CODE: [u8; 12] = [0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14];

// ============================================================================
// Pure-integer helpers & YM3012 floating-point DAC transfer
// ============================================================================

#[inline]
const fn bitfield(value: u32, start: u32, length: u32) -> u32 {
    (value >> start) & ((1u32 << length) - 1)
}

#[inline]
const fn abs_diff_u32(a: u32, b: u32) -> u32 {
    if a >= b { a - b } else { b - a }
}

#[inline]
fn attenuation_to_volume(input: u32) -> u32 {
    let shift = input >> 8;
    if shift >= 32 {
        0
    } else {
        u32::from(POWER_TABLE[(input & 0xff) as usize]) >> shift
    }
}

#[inline]
fn attenuation_increment(rate: u32, index: u32) -> u32 {
    bitfield(INCREMENT_TABLE[(rate & 63) as usize], 4 * (index & 7), 4)
}

#[inline]
fn detune_adjustment(detune: u32, keycode: u32) -> i32 {
    let result = i32::from(DETUNE_ADJUSTMENT[(keycode & 31) as usize][(detune & 3) as usize]);
    if (detune & 4) != 0 {
        -result
    } else {
        result
    }
}

#[inline]
const fn effective_rate(rawrate: u32, ksr: u32) -> u8 {
    if rawrate == 0 {
        0
    } else {
        let sum = rawrate + ksr;
        if sum > 63 {
            63
        } else {
            sum as u8
        }
    }
}

/// Converts a 13-bit OPZ `block_freq` (`BBBCCCCFFFFFF`) and signed `1/64`-semitone
/// `delta` into a `10.10` operator phase step (`MUL = 1`).
#[inline]
pub fn opz_key_code_to_phase_step(block_freq: u32, delta: i32) -> u32 {
    let block = i64::from(bitfield(block_freq,10,3));
    let adjusted = bitfield(block_freq,6,4)-bitfield(block_freq,8,2);
    let within = i64::from((adjusted<<6)|bitfield(block_freq,0,6));
    let absolute = (block*768+within+i64::from(delta)).clamp(0,8*768-1);
    OPM_PHASE_STEP[(absolute%768) as usize] >> (7-(absolute/768) as u32)
}

/// Fixed-frequency scale. The pinned ymfm reference uses 75 fractional units
/// per Hz, despite a 20-bit phase accumulator and 12-bit substep. NominalHz
/// restores the missing factor 1024; the hardware mapping still needs measurement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FixedFrequencyScale {
    #[default]
    NominalHz,
    PinnedYmfm,
}
fn fixed_phase_step(freq:u32,substep:&mut u16,scale:FixedFrequencyScale)->u32 {
    let coefficient=match scale{FixedFrequencyScale::NominalHz=>76800,FixedFrequencyScale::PinnedYmfm=>75};
    let acc=u64::from(*substep)+u64::from(freq)*coefficient;
    *substep=(acc&0xfff) as u16;
    (acc>>12) as u32
}

/// Simulates the serial floating-point truncation of the companion Yamaha YM3012
/// DAC (`10`-bit mantissa + `3`-bit exponent) paired with the YM2414 in the TX81Z.
#[inline]
pub const fn roundtrip_ym3012(value: i32) -> i16 {
    if value < -32768 {
        return -32768;
    }
    if value > 32767 {
        return 32767;
    }
    let word = encode_ym3012_word(value as i16);
    match decode_ym3012_word(word) {
        Some(decoded) => decoded,
        None => 0,
    }
}

/// Converts a target fundamental frequency in Hz (at nominal `55,930.39 Hz` OPZ
/// sample rate) into `(kc, kf_reg)` (`0x28` Key Code and `0x30` Key Fraction `<< 2`).
#[inline]
pub fn hz_to_opz_kc_kf(hz: f32) -> (u8, u8) {
    if !hz.is_finite() || hz <= 0.0_f32 {
        return (0x00, 0x00);
    }
    let target_f = hz * ((1u32 << 20) as f32 / OPZ_SAMPLE_RATE_HZ);
    let min_step = OPM_PHASE_STEP[0] >> 7;
    if target_f <= min_step as f32 {
        return (0x00, 0x00);
    }
    if target_f >= OPM_PHASE_STEP[767] as f32 {
        return (0x7e, 0xfc);
    }
    let target = (target_f + 0.5_f32) as u32;

    let mut block = 7u32;
    let mut b = 0u32;
    while b < 8 {
        let max_in_block = OPM_PHASE_STEP[767] >> (b ^ 7);
        if target <= max_in_block {
            block = b;
            break;
        }
        b += 1;
    }

    let shift = block ^ 7;
    let scaled = target << shift;

    let mut lo = 0usize;
    let mut hi = 767usize;
    while lo < hi {
        let mid = (lo + hi) >> 1;
        if OPM_PHASE_STEP[mid] < scaled {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let best = if lo > 0 {
        let prev_err = abs_diff_u32(OPM_PHASE_STEP[lo - 1] >> shift, target);
        let curr_err = abs_diff_u32(OPM_PHASE_STEP[lo] >> shift, target);
        if prev_err <= curr_err {
            lo - 1
        } else {
            lo
        }
    } else {
        0
    };

    let semitone = best >> 6;
    let kf = (best & 0x3f) as u8;
    let kc = ((block as u8) << 4) | SEMITONE_TO_NOTE_CODE[semitone.min(11)];
    (kc, kf << 2)
}

// ============================================================================
// Envelope State (including OPZ 5th-stage Pseudo-Reverb) & Host Bus Callbacks
// ============================================================================

/// Hardware 5-stage envelope generator state for a YM2414 OPZ operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum OpzEnvelopeState {
    Attack = 1,
    Decay = 2,
    Sustain = 3,
    Release = 4,
    /// OPZ pseudo-reverb stage entered during release once attenuation >= `-18 dB` (`0x0c0`).
    Reverb = 5,
}

/// Host bus callbacks for external timer scheduling, write-busy timing, IRQ line
/// transitions, and the 2-bit `CT` output port (`0x1B >> 6`).
pub trait OpzCallbacks {
    fn set_timer(&mut self, _timer: usize, _duration_in_clocks: i32) {}
    fn set_busy_end(&mut self, _clocks: u32) {}
    fn is_busy(&self) -> bool {
        false
    }
    fn update_irq(&mut self, _asserted: bool) {}
    fn write_io(&mut self, _port: u8, _data: u8) {}
}

/// Zero-sized no-op callback implementation for standalone synthesis.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopOpzCallbacks;

impl OpzCallbacks for NoopOpzCallbacks {}

// ============================================================================
// OPZ Operator, Channel, and Multiplexed Register File
// ============================================================================

#[derive(Clone, Copy, Debug)]
struct OpzOpDataCache {
    phase_step: u32,
    total_level: u16,
    block_freq: u16,
    eg_sustain: u16,
    detune: i8,
    multiple: u8, // 4.4 fixed-point ((mul << 4) | fine; mul == 0 -> 0x08 | fine)
    waveform: u8, // 0..=7
    eg_shift: u8, // 0..=3
    eg_rate: [u8; 5],
}

impl Default for OpzOpDataCache {
    fn default() -> Self {
        Self::new()
    }
}

impl OpzOpDataCache {
    const fn new() -> Self {
        Self {
            phase_step: 0,
            total_level: 0x3f8,
            block_freq: 0,
            eg_sustain: 0,
            detune: 0,
            multiple: 0x10,
            waveform: 0,
            eg_shift: 0,
            eg_rate: [0; 5],
        }
    }

    #[inline]
    fn rate(&self, state: OpzEnvelopeState) -> u32 {
        u32::from(self.eg_rate[(state as usize) - 1])
    }
}

#[derive(Clone, Copy, Debug)]
struct OpzOperator {
    phase: u32,
    env_attenuation: u16,
    env_state: OpzEnvelopeState,
    key_state: u8,
    keyon_live: u8,
    choffs: u8,
    opoffs: u8,
    cache: OpzOpDataCache,
}

impl OpzOperator {
    const fn new(choffs: u8, opoffs: u8) -> Self {
        Self {
            phase: 0,
            env_attenuation: 0x3ff,
            env_state: OpzEnvelopeState::Release,
            key_state: 0,
            keyon_live: 0,
            choffs,
            opoffs,
            cache: OpzOpDataCache::new(),
        }
    }

    #[inline]
    fn reset(&mut self) {
        self.phase = 0;
        self.env_attenuation = 0x3ff;
        self.env_state = OpzEnvelopeState::Release;
        self.key_state = 0;
        self.keyon_live = 0;
    }

    #[inline]
    fn keyonoff(&mut self, on: u32, kind: u8) {
        self.keyon_live = (self.keyon_live & !(1u8 << kind)) | (((on & 1) as u8) << kind);
    }

    #[inline]
    fn prepare(&mut self, regs: &mut OpzRegisters) -> bool {
        regs.cache_operator_data(
            usize::from(self.choffs),
            usize::from(self.opoffs),
            &mut self.cache,
        );
        self.clock_keystate(u8::from(self.keyon_live != 0));
        self.keyon_live &= !(1u8 << KEYON_CSM);
        self.env_state != OpzEnvelopeState::Reverb || self.env_attenuation < EG_QUIET
    }

    #[inline]
    fn start_attack(&mut self) {
        if self.env_state == OpzEnvelopeState::Attack {
            return;
        }
        self.env_state = OpzEnvelopeState::Attack;
        self.phase = 0;
        if self.cache.rate(OpzEnvelopeState::Attack) >= 62 {
            self.env_attenuation = 0;
        }
    }

    #[inline]
    fn start_release(&mut self) {
        if (self.env_state as u8) >= (OpzEnvelopeState::Release as u8) {
            return;
        }
        self.env_state = OpzEnvelopeState::Release;
    }

    #[inline]
    fn clock_keystate(&mut self, keystate: u8) {
        if (keystate ^ self.key_state) != 0 {
            self.key_state = keystate;
            if keystate != 0 {
                self.start_attack();
            } else {
                self.start_release();
            }
        }
    }

    #[inline]
    fn clock(&mut self, regs: &mut OpzRegisters, env_counter: u32, lfo_raw_pm: i32) {
        if (env_counter & 3) == 0 {
            self.clock_envelope(env_counter >> 2);
        }
        let mut phase_step = self.cache.phase_step;
        if phase_step == PHASE_STEP_DYNAMIC {
            phase_step = regs.compute_phase_step(
                usize::from(self.choffs),
                usize::from(self.opoffs),
                &self.cache,
                lfo_raw_pm,
            );
        }
        self.phase = self.phase.wrapping_add(phase_step);
    }

    #[inline]
    fn clock_envelope(&mut self, env_counter: u32) {
        if self.env_state == OpzEnvelopeState::Attack && self.env_attenuation == 0 {
            self.env_state = OpzEnvelopeState::Decay;
        }
        if self.env_state == OpzEnvelopeState::Decay && self.env_attenuation >= self.cache.eg_sustain
        {
            self.env_state = OpzEnvelopeState::Sustain;
        }

        let rate = self.cache.rate(self.env_state);
        let rate_shift = rate >> 2;
        let shifted = env_counter.wrapping_shl(rate_shift);
        if (shifted & 0x7ff) != 0 {
            return;
        }

        let shift_pos = if rate_shift <= 11 { 11 } else { rate_shift };
        let relevant_bits = (shifted >> shift_pos) & 0x7;
        let increment = attenuation_increment(rate, relevant_bits);

        if self.env_state == OpzEnvelopeState::Attack {
            if rate < 62 {
                let delta =
                    ((!u32::from(self.env_attenuation)).wrapping_mul(increment) >> 4) as u16;
                self.env_attenuation = self.env_attenuation.wrapping_add(delta);
            }
        } else {
            let next = self.env_attenuation.wrapping_add(increment as u16);
            self.env_attenuation = if next >= 0x400 { 0x3ff } else { next };
            if self.env_state == OpzEnvelopeState::Release
                && self.env_attenuation >= EG_REVERB_THRESHOLD
            {
                self.env_state = OpzEnvelopeState::Reverb;
            }
        }
    }

    #[inline]
    fn envelope_attenuation(&self, am_enable: bool, am_offset: u32) -> u32 {
        let mut result = u32::from(self.env_attenuation) >> self.cache.eg_shift;
        if am_enable {
            result += am_offset;
        }
        result += u32::from(self.cache.total_level);
        if result > 0x3ff {
            0x3ff
        } else {
            result
        }
    }

    #[inline]
    fn compute_volume(&self, am_enable: bool, phase: u32, am_offset: u32) -> i32 {
        if self.env_attenuation > EG_QUIET {
            return 0;
        }
        let wf = (self.cache.waveform & 7) as usize;
        let wave_att = u32::from(OPZ_WAVEFORMS[wf][(phase as usize) & (WAVEFORM_LENGTH - 1)]);
        let env_att = self.envelope_attenuation(am_enable, am_offset) << 2;
        let result = attenuation_to_volume((wave_att & 0x7fff) + env_att) as i32;
        if (wave_att & 0x8000) != 0 {
            -result
        } else {
            result
        }
    }

    #[inline]
    fn compute_noise_volume(&self, am_enable: bool, noise_state: u8, am_offset: u32) -> i32 {
        let result = ((self.envelope_attenuation(am_enable, am_offset) ^ 0x3ff) << 1) as i32;
        if (noise_state & 1) != 0 {
            -result
        } else {
            result
        }
    }

    #[inline]
    fn phase_10bit(&self) -> u32 {
        self.phase >> 10
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct OpzChannel {
    feedback: [i16; 2],
    feedback_in: i16,
}

impl OpzChannel {
    const fn new() -> Self {
        Self {
            feedback: [0, 0],
            feedback_in: 0,
        }
    }

    #[inline]
    fn reset(&mut self) {
        self.feedback = [0, 0];
        self.feedback_in = 0;
    }

    #[inline]
    const fn op_indices(ch: usize) -> [usize; 4] {
        // Hardware OPZ slot mapping: [O1 (ch+0), O2 (ch+16), O3 (ch+8), O4 (ch+24)].
        [ch, ch + 16, ch + 8, ch + 24]
    }
}

#[derive(Clone, Debug)]
struct OpzRegisters {
    lfo_counter: [u32; 2],
    noise_lfsr: u32,
    noise_counter: u8,
    noise_state: u8,
    lfo_am: [u8; 2],
    regdata: [u8; REGISTERS_LEN],
    phase_substep: [u16; OPERATOR_COUNT],
    lfo_noise_table: [i16; LFO_WAVEFORM_LENGTH],
    fixed_scale: FixedFrequencyScale,
}

impl OpzRegisters {
    const fn new() -> Self {
        let mut regdata = [0u8; REGISTERS_LEN];
        let mut ch = 0x30usize;
        while ch < 0x38 {
            regdata[ch] = 0x01;
            ch += 1;
        }
        Self {
            lfo_counter: [0, 0],
            noise_lfsr: 1,
            noise_counter: 0,
            noise_state: 0,
            lfo_am: [0, 0],
            regdata,
            phase_substep: [0u16; OPERATOR_COUNT],
            lfo_noise_table: [0i16; LFO_WAVEFORM_LENGTH],
            fixed_scale: FixedFrequencyScale::NominalHz,
        }
    }

    fn reset(&mut self) {
        self.regdata = [0u8; REGISTERS_LEN];
        self.phase_substep = [0u16; OPERATOR_COUNT];
        let mut ch = 0x30usize;
        while ch < 0x38 {
            self.regdata[ch] = 0x01;
            ch += 1;
        }
    }

    #[inline]
    fn byte(&self, offset: usize, start: u32, count: u32, extra: usize) -> u32 {
        bitfield(u32::from(self.regdata[offset + extra]), start, count)
    }

    #[inline]
    fn word(
        &self,
        offset1: usize,
        start1: u32,
        count1: u32,
        offset2: usize,
        start2: u32,
        count2: u32,
        extra: usize,
    ) -> u32 {
        (self.byte(offset1, start1, count1, extra) << count2)
            | self.byte(offset2, start2, count2, extra)
    }

    #[inline]
    fn noise_frequency(&self) -> u8 {
        self.byte(0x0f, 0, 5, 0) as u8
    }
    #[inline]
    fn noise_enable(&self) -> u32 {
        self.byte(0x0f, 7, 1, 0)
    }
    #[inline]
    fn timer_a_value(&self) -> u32 {
        self.word(0x10, 0, 8, 0x11, 0, 2, 0)
    }
    #[inline]
    fn timer_b_value(&self) -> u32 {
        self.byte(0x12, 0, 8, 0)
    }
    #[inline]
    fn csm(&self) -> u32 {
        self.byte(0x14, 7, 1, 0)
    }
    #[inline]
    fn reset_timer_b(&self) -> u32 {
        self.byte(0x14, 5, 1, 0)
    }
    #[inline]
    fn reset_timer_a(&self) -> u32 {
        self.byte(0x14, 4, 1, 0)
    }
    #[inline]
    fn enable_timer_b(&self) -> u32 {
        self.byte(0x14, 3, 1, 0)
    }
    #[inline]
    fn enable_timer_a(&self) -> u32 {
        self.byte(0x14, 2, 1, 0)
    }
    #[inline]
    fn load_timer_b(&self) -> u32 {
        self.byte(0x14, 1, 1, 0)
    }
    #[inline]
    fn load_timer_a(&self) -> u32 {
        self.byte(0x14, 0, 1, 0)
    }
    #[inline]
    fn lfo2_pm_depth(&self) -> u32 {
        self.byte(0x188, 0, 7, 0)
    }
    #[inline]
    fn lfo2_rate(&self) -> u32 {
        self.byte(0x16, 0, 8, 0)
    }
    #[inline]
    fn lfo2_am_depth(&self) -> u32 {
        self.byte(0x17, 0, 7, 0)
    }
    #[inline]
    fn lfo_rate(&self) -> u32 {
        self.byte(0x18, 0, 8, 0)
    }
    #[inline]
    fn lfo_am_depth(&self) -> u32 {
        self.byte(0x19, 0, 7, 0)
    }
    #[inline]
    fn lfo_pm_depth(&self) -> u32 {
        self.byte(0x189, 0, 7, 0)
    }
    #[inline]
    fn output_bits(&self) -> u8 {
        self.byte(0x1b, 6, 2, 0) as u8
    }
    #[inline]
    fn lfo2_sync(&self) -> u32 {
        self.byte(0x1b, 5, 1, 0)
    }
    #[inline]
    fn lfo_sync(&self) -> u32 {
        self.byte(0x1b, 4, 1, 0)
    }
    #[inline]
    fn lfo2_waveform(&self) -> usize {
        self.byte(0x1b, 2, 2, 0) as usize
    }
    #[inline]
    fn lfo_waveform(&self) -> usize {
        self.byte(0x1b, 0, 2, 0) as usize
    }

    #[inline]
    fn ch_output_any(&self, ch: usize) -> u32 {
        self.byte(0x20, 7, 1, ch) | self.byte(0x30, 0, 1, ch)
    }
    #[inline]
    fn ch_output_0(&self, ch: usize) -> u32 {
        self.byte(0x30, 0, 1, ch)
    }
    #[inline]
    fn ch_output_1(&self, ch: usize) -> u32 {
        self.byte(0x20, 7, 1, ch) | self.byte(0x30, 0, 1, ch)
    }
    #[inline]
    fn ch_key_on(&self, ch: usize) -> u32 {
        self.byte(0x20, 6, 1, ch)
    }
    #[inline]
    fn ch_feedback(&self, ch: usize) -> u32 {
        self.byte(0x20, 3, 3, ch)
    }
    #[inline]
    fn ch_algorithm(&self, ch: usize) -> usize {
        self.byte(0x20, 0, 3, ch) as usize
    }
    #[inline]
    fn ch_block_freq(&self, ch: usize) -> u32 {
        self.word(0x28, 0, 7, 0x30, 2, 6, ch)
    }
    #[inline]
    fn ch_lfo_pm_sens(&self, ch: usize) -> u32 {
        self.byte(0x38, 4, 3, ch)
    }
    #[inline]
    fn ch_lfo_am_sens(&self, ch: usize) -> u32 {
        self.byte(0x38, 0, 2, ch)
    }
    #[inline]
    fn ch_lfo2_pm_sens(&self, ch: usize) -> u32 {
        self.byte(0x180, 4, 3, ch)
    }
    #[inline]
    fn ch_lfo2_am_sens(&self, ch: usize) -> u32 {
        self.byte(0x180, 0, 2, ch)
    }

    #[inline]
    fn op_detune(&self, op: usize) -> u32 {
        self.byte(0x40, 4, 3, op)
    }
    #[inline]
    fn op_multiple(&self, op: usize) -> u32 {
        self.byte(0x40, 0, 4, op)
    }
    #[inline]
    fn op_fix_range(&self, op: usize) -> u32 {
        self.byte(0x40, 4, 3, op)
    }
    #[inline]
    fn op_fix_frequency(&self, op: usize) -> u32 {
        self.byte(0x40, 0, 4, op)
    }
    #[inline]
    fn op_waveform(&self, op: usize) -> u32 {
        self.byte(0x100, 4, 3, op)
    }
    #[inline]
    fn op_fine(&self, op: usize) -> u32 {
        self.byte(0x100, 0, 4, op)
    }
    #[inline]
    fn op_total_level(&self, op: usize) -> u32 {
        self.byte(0x60, 0, 7, op)
    }
    #[inline]
    fn op_ksr(&self, op: usize) -> u32 {
        self.byte(0x80, 6, 2, op)
    }
    #[inline]
    fn op_fix_mode(&self, op: usize) -> u32 {
        self.byte(0x80, 5, 1, op)
    }
    #[inline]
    fn op_attack_rate(&self, op: usize) -> u32 {
        self.byte(0x80, 0, 5, op)
    }
    #[inline]
    fn op_lfo_am_enable(&self, op: usize) -> bool {
        self.byte(0xa0, 7, 1, op) != 0
    }
    #[inline]
    fn op_decay_rate(&self, op: usize) -> u32 {
        self.byte(0xa0, 0, 5, op)
    }
    #[inline]
    fn op_detune2(&self, op: usize) -> usize {
        self.byte(0xc0, 6, 2, op) as usize
    }
    #[inline]
    fn op_sustain_rate(&self, op: usize) -> u32 {
        self.byte(0xc0, 0, 5, op)
    }
    #[inline]
    fn op_eg_shift(&self, op: usize) -> u32 {
        self.byte(0x120, 6, 2, op)
    }
    #[inline]
    fn op_reverb_rate(&self, op: usize) -> u32 {
        self.byte(0x120, 0, 3, op)
    }
    #[inline]
    fn op_sustain_level(&self, op: usize) -> u32 {
        self.byte(0xe0, 4, 4, op)
    }
    #[inline]
    fn op_release_rate(&self, op: usize) -> u32 {
        self.byte(0xe0, 0, 4, op)
    }

    fn write(&mut self, index: u16, data: u8) -> Option<(usize, u8)> {
        let idx = usize::from(index);
        if idx >= REGISTERS_LEN {
            return None;
        }

        if idx == 0x17 && (data & 0x80) != 0 {
            self.regdata[0x188] = data;
        } else if idx == 0x19 && (data & 0x80) != 0 {
            self.regdata[0x189] = data;
        } else if (idx & 0xf8) == 0x38 && (data & 0x80) != 0 {
            self.regdata[0x180 + (idx & 7)] = data;
        } else if (idx & 0xe0) == 0x40 && (data & 0x80) != 0 {
            self.regdata[0x100 + (idx & 0x1f)] = data;
        } else if (idx & 0xe0) == 0xc0 && (data & 0x20) != 0 {
            self.regdata[0x120 + (idx & 0x1f)] = data;
        } else if idx < 0x100 {
            self.regdata[idx] = data;
        }

        if idx == 0x08 {
            let chan = usize::from(data & 7);
            self.regdata[0xe0 + chan] = self.regdata[0x140 + chan];
            self.regdata[0xe0 + chan + 8] = self.regdata[0x140 + chan + 8];
            self.regdata[0xe0 + chan + 16] = self.regdata[0x140 + chan + 16];
            self.regdata[0xe0 + chan + 24] = self.regdata[0x140 + chan + 24];
            self.regdata[0x120 + chan] = self.regdata[0x160 + chan];
            self.regdata[0x120 + chan + 8] = self.regdata[0x160 + chan + 8];
            self.regdata[0x120 + chan + 16] = self.regdata[0x160 + chan + 16];
            self.regdata[0x120 + chan + 24] = self.regdata[0x160 + chan + 24];
        }

        let is_setting_preset = (self.regdata[0x100 + (idx & 0x1f)] & 0x80) != 0;
        if is_setting_preset {
            if (idx & 0xe0) == 0xe0 {
                self.regdata[0x140 + (idx & 0x1f)] = data;
                self.regdata[0x100 + (idx & 0x1f)] &= 0x7f;
            } else if (idx & 0xe0) == 0xc0 && (data & 0x20) != 0 {
                self.regdata[0x160 + (idx & 0x1f)] = data;
            }
        }

        if (idx & 0xf8) == 0x20 && ((idx & 7) as u8) == (self.regdata[0x08] & 7) {
            let channel = idx & 7;
            let opmask = if self.ch_key_on(channel) != 0 { 0x0f } else { 0x00 };
            if opmask != 0 {
                if self.lfo_sync() != 0 {
                    self.lfo_counter[0] = 0;
                }
                if self.lfo2_sync() != 0 {
                    self.lfo_counter[1] = 0;
                }
            }
            return Some((channel, opmask));
        }

        None
    }

    fn clock_noise_and_lfo(&mut self) -> i32 {
        let freq = self.noise_frequency();
        let mut rep = 0;
        while rep < 2 {
            self.noise_lfsr <<= 1;
            let bit17 = (self.noise_lfsr >> 17) & 1;
            let bit14 = (self.noise_lfsr >> 14) & 1;
            self.noise_lfsr |= bit17 ^ bit14 ^ 1;

            let old_cnt = self.noise_counter;
            self.noise_counter = self.noise_counter.wrapping_add(1);
            if old_cnt >= freq {
                self.noise_counter = 0;
                self.noise_state = ((self.noise_lfsr >> 17) & 1) as u8;
            }
            rep += 1;
        }

        let rate0 = self.lfo_rate();
        let rate1 = self.lfo2_rate();
        self.lfo_counter[0] = self.lfo_counter[0]
            .wrapping_add((0x10 | bitfield(rate0, 0, 4)) << bitfield(rate0, 4, 4));
        self.lfo_counter[1] = self.lfo_counter[1]
            .wrapping_add((0x10 | bitfield(rate1, 0, 4)) << bitfield(rate1, 4, 4));
        let lfo0 = bitfield(self.lfo_counter[0], 22, 8) as usize;
        let lfo1 = bitfield(self.lfo_counter[1], 22, 8) as usize;

        let lfo_noise = bitfield(self.noise_lfsr, 17, 8) as u16;
        let packed_noise = (lfo_noise | (lfo_noise << 8)) as i16;
        self.lfo_noise_table[(lfo0 + 1) & 0xff] = packed_noise;
        self.lfo_noise_table[(lfo1 + 1) & 0xff] = packed_noise;

        let wf0 = self.lfo_waveform();
        let ampm0 = if wf0 < 3 {
            i32::from(LFO_STATIC_WAVEFORMS[wf0][lfo0])
        } else {
            i32::from(self.lfo_noise_table[lfo0])
        };

        let wf1 = self.lfo2_waveform();
        let ampm1 = if wf1 < 3 {
            i32::from(LFO_STATIC_WAVEFORMS[wf1][lfo1])
        } else {
            i32::from(self.lfo_noise_table[lfo1])
        };

        self.lfo_am[0] = (((ampm0 & 0xff) as u32 * self.lfo_am_depth()) >> 7) as u8;
        self.lfo_am[1] = (((ampm1 & 0xff) as u32 * self.lfo2_am_depth()) >> 7) as u8;

        let pm0 = ((ampm0 >> 8) * (self.lfo_pm_depth() as i32)) >> 7;
        let pm1 = ((ampm1 >> 8) * (self.lfo2_pm_depth() as i32)) >> 7;
        (pm0 & 0xff) | (pm1 << 8)
    }

    #[inline]
    fn lfo_am_offset(&self, choffs: usize) -> u32 {
        let mut result = 0u32;
        let ams1 = self.ch_lfo_am_sens(choffs);
        if ams1 != 0 {
            result = u32::from(self.lfo_am[0]) << (ams1 - 1);
        }
        let ams2 = self.ch_lfo2_am_sens(choffs);
        if ams2 != 0 {
            result += u32::from(self.lfo_am[1]) << (ams2 - 1);
        }
        result
    }

    fn cache_operator_data(&mut self, choffs: usize, opoffs: usize, cache: &mut OpzOpDataCache) {
        cache.waveform = self.op_waveform(opoffs) as u8;

        let block_freq = self.ch_block_freq(choffs);
        cache.block_freq = block_freq as u16;
        let keycode = bitfield(block_freq, 8, 5);

        cache.detune = detune_adjustment(self.op_detune(opoffs), keycode) as i8;

        let mut mul = self.op_multiple(opoffs) << 4;
        if mul == 0 {
            mul = 0x08;
        }
        mul |= self.op_fine(opoffs);
        cache.multiple = mul as u8;

        if self.op_fix_mode(opoffs) == 0
            && (self.lfo_pm_depth() == 0 || self.ch_lfo_pm_sens(choffs) == 0)
            && (self.lfo2_pm_depth() == 0 || self.ch_lfo2_pm_sens(choffs) == 0)
        {
            cache.phase_step = self.compute_phase_step(choffs, opoffs, cache, 0);
        } else {
            cache.phase_step = PHASE_STEP_DYNAMIC;
        }

        cache.total_level = (self.op_total_level(opoffs) << 3) as u16;

        let mut sl = self.op_sustain_level(opoffs);
        sl |= (sl + 1) & 0x10;
        cache.eg_sustain = (sl << 5) as u16;

        let ksrval = keycode >> (self.op_ksr(opoffs) ^ 3);
        let ar = effective_rate(self.op_attack_rate(opoffs) * 2, ksrval);
        let d1r = effective_rate(self.op_decay_rate(opoffs) * 2, ksrval);
        let d2r = effective_rate(self.op_sustain_rate(opoffs) * 2, ksrval);
        let rr = effective_rate(self.op_release_rate(opoffs) * 4 + 2, ksrval);
        let mut rev_rate = rr;
        let rev = self.op_reverb_rate(opoffs);
        if rev != 0 {
            let candidate = effective_rate(rev * 4 + 2, ksrval);
            if candidate < rev_rate {
                rev_rate = candidate;
            }
        }
        cache.eg_rate = [ar, d1r, d2r, rr, rev_rate];

        cache.eg_shift = if (opoffs & 0x18) == 0 {
            0
        } else {
            self.op_eg_shift(opoffs) as u8
        };
    }

    fn compute_phase_step(
        &mut self,
        choffs: usize,
        opoffs: usize,
        cache: &OpzOpDataCache,
        lfo_raw_pm: i32,
    ) -> u32 {
        if self.op_fix_mode(opoffs) != 0 {
            let mut freq = self.op_fix_frequency(opoffs) << 4;
            if freq == 0 {
                freq = 8;
            }
            freq |= self.op_fine(opoffs);
            freq <<= self.op_fix_range(opoffs);

            fixed_phase_step(freq,&mut self.phase_substep[opoffs],self.fixed_scale)
        } else {
            let mut delta = DETUNE2_DELTA[self.op_detune2(opoffs)];

            let pms1 = self.ch_lfo_pm_sens(choffs);
            if pms1 != 0 {
                let raw0 = i32::from(lfo_raw_pm as i8);
                if pms1 < 6 {
                    delta += raw0 >> (6 - pms1);
                } else {
                    delta += raw0 << (pms1 - 5);
                }
            }

            let pms2 = self.ch_lfo2_pm_sens(choffs);
            if pms2 != 0 {
                let raw1 = i32::from((lfo_raw_pm >> 8) as i8);
                if pms2 < 6 {
                    delta += raw1 >> (6 - pms2);
                } else {
                    delta += raw1 << (pms2 - 5);
                }
            }

            let mut phase_step = opz_key_code_to_phase_step(u32::from(cache.block_freq), delta);
            phase_step = phase_step.wrapping_add(i32::from(cache.detune) as u32);
            (phase_step.wrapping_mul(u32::from(cache.multiple))) >> 4
        }
    }
}

// ============================================================================
// Full 8-Channel, 32-Operator Ym2414Core ("OPZ")
// ============================================================================

/// Complete 8-channel, 32-operator Yamaha YM2414 ("OPZ" — TX81Z / DX11) core.
///
/// Stack footprint is `<= 2.5 KiB` (`#![no_std]`, zero heap allocations), keeping
/// all 8 OPZ waveforms, power/increment/detune/phase tables, and static LFO
/// waveforms in compile-time `.rodata`.
#[derive(Clone, Debug)]
pub struct Ym2414Core {
    regs: OpzRegisters,
    channels: [OpzChannel; CHANNEL_COUNT],
    operators: [OpzOperator; OPERATOR_COUNT],
    env_counter: u32,
    prepare_count: u16,
    active_channels: u8,
    modified_channels: u8,
    status: u8,
    clock_prescale: u8,
    irq_mask: u8,
    irq_state: bool,
    timer_running: [bool; 2],
    timer_clocks_left: [i32; 2],
    busy_clocks_left: u32,
    total_clocks: u8,
    address: u8,
    ym3012_enabled: bool,
}

const _: () = assert!(core::mem::size_of::<Ym2414Core>() <= 2_560);

impl Default for Ym2414Core {
    fn default() -> Self {
        Self::new()
    }
}

impl Ym2414Core {
    /// Creates a reset YM2414 OPZ core with `YM3012` output quantization enabled.
    pub fn new() -> Self {
        let channels = [OpzChannel::new(); CHANNEL_COUNT];
        let mut operators = [OpzOperator::new(0, 0); OPERATOR_COUNT];
        let mut op = 0usize;
        while op < OPERATOR_COUNT {
            operators[op] = OpzOperator::new((op & 7) as u8, op as u8);
            op += 1;
        }
        let mut core = Self {
            regs: OpzRegisters::new(),
            channels,
            operators,
            env_counter: 0,
            prepare_count: 0,
            active_channels: ALL_CHANNELS,
            modified_channels: ALL_CHANNELS,
            status: 0,
            clock_prescale: DEFAULT_PRESCALE,
            irq_mask: STATUS_TIMERA | STATUS_TIMERB,
            irq_state: false,
            timer_running: [false, false],
            timer_clocks_left: [-1, -1],
            busy_clocks_left: 0,
            total_clocks: 0,
            address: 0,
            ym3012_enabled: true,
        };
        core.reset();
        core
    }

    /// Resets registers, operators, channels, timers, and status flags.
    pub fn reset(&mut self) {
        let mut cb = NoopOpzCallbacks;
        self.reset_with_callbacks(&mut cb);
    }

    /// Resets the IC and notifies `callbacks` of timer cancellation and IRQ clear.
    pub fn reset_with_callbacks<C: OpzCallbacks>(&mut self, callbacks: &mut C) {
        self.set_reset_status(0, 0xff, callbacks);
        self.regs.reset();
        self.busy_clocks_left = 0;
        self.engine_mode_write(0, callbacks);

        let mut ch = 0usize;
        while ch < CHANNEL_COUNT {
            self.channels[ch].reset();
            ch += 1;
        }
        let mut op = 0usize;
        while op < OPERATOR_COUNT {
            self.operators[op].reset();
            op += 1;
        }
    }

    #[inline]
    pub fn ym3012_enabled(&self) -> bool {
        self.ym3012_enabled
    }

    #[inline]
    pub fn set_ym3012_enabled(&mut self, enabled: bool) {
        self.ym3012_enabled = enabled;
    }

    /// Select legacy upstream scaling only for differential testing.
    pub fn set_fixed_frequency_scale(&mut self, scale:FixedFrequencyScale) {
        self.regs.fixed_scale=scale;
        self.regs.phase_substep=[0;OPERATOR_COUNT];
        self.invalidate_caches();
    }

    #[inline]
    pub fn clock_prescale(&self) -> u8 {
        self.clock_prescale
    }

    #[inline]
    pub fn set_clock_prescale(&mut self, prescale: u8) {
        self.clock_prescale = prescale.max(1);
    }

    #[inline]
    pub fn sample_rate(&self, input_clock: u32) -> u32 {
        input_clock / ((OPERATOR_COUNT as u32) * u32::from(self.clock_prescale.max(1)))
    }

    #[inline]
    pub fn invalidate_caches(&mut self) {
        self.modified_channels = ALL_CHANNELS;
    }

    #[inline]
    pub fn irq_asserted(&self) -> bool {
        self.irq_state
    }

    #[inline]
    pub fn ct_outputs(&self) -> u8 {
        self.regs.output_bits()
    }

    #[inline]
    pub fn register_raw(&self, reg: usize) -> u8 {
        if reg < REGISTERS_LEN {
            self.regs.regdata[reg]
        } else {
            0
        }
    }

    #[inline]
    pub fn read_status(&self) -> u8 {
        let mut status = self.status & !STATUS_BUSY;
        if self.busy_clocks_left > 0 {
            status |= STATUS_BUSY;
        }
        status
    }

    #[inline]
    pub fn read_status_with<C: OpzCallbacks>(&self, callbacks: &C) -> u8 {
        let mut status = self.status & !STATUS_BUSY;
        if callbacks.is_busy() {
            status |= STATUS_BUSY;
        }
        status
    }

    #[inline]
    pub fn read(&self, offset: u32) -> u8 {
        if (offset & 1) == 0 {
            0xff
        } else {
            self.read_status()
        }
    }

    #[inline]
    pub fn write_address(&mut self, data: u8) {
        self.address = data;
    }

    #[inline]
    pub fn write_data(&mut self, data: u8) {
        let mut cb = NoopOpzCallbacks;
        self.write_data_with(data, &mut cb);
    }

    #[inline]
    pub fn write_data_with<C: OpzCallbacks>(&mut self, data: u8, callbacks: &mut C) {
        let addr = self.address;
        self.engine_write(u16::from(addr), data, callbacks);
        if addr == 0x1b {
            callbacks.write_io(0, data >> 6);
        }
        let busy = 32 * u32::from(self.clock_prescale);
        self.busy_clocks_left = busy;
        callbacks.set_busy_end(busy);
    }

    #[inline]
    pub fn write(&mut self, offset: u32, data: u8) {
        let mut cb = NoopOpzCallbacks;
        self.write_with(offset, data, &mut cb);
    }

    #[inline]
    pub fn write_with<C: OpzCallbacks>(&mut self, offset: u32, data: u8, callbacks: &mut C) {
        if (offset & 1) == 0 {
            self.write_address(data);
        } else {
            self.write_data_with(data, callbacks);
        }
    }

    #[inline]
    pub fn write_reg(&mut self, reg: u8, data: u8) {
        self.write_address(reg);
        self.write_data(data);
    }

    #[inline]
    pub fn write_reg_with<C: OpzCallbacks>(&mut self, reg: u8, data: u8, callbacks: &mut C) {
        self.write_address(reg);
        self.write_data_with(data, callbacks);
    }

    /// Programs a complete [`OpzChannelPatch`] onto `channel` (`0..8`) using the
    /// hardware TX81Z preset-shadow write sequence so subsequent `0x08` channel
    /// selections preserve `D1L/RR` and `EGS/REV`.
    pub fn load_channel_patch(&mut self, channel: usize, patch: &OpzChannelPatch) {
        if channel >= CHANNEL_COUNT {
            return;
        }
        let ch = channel as u8;
        self.write_reg(0x08, ch);

        let slot_offsets: [u8; 4] = [ch, ch + 16, ch + 8, ch + 24];
        let mut i = 0usize;
        while i < 4 {
            let slot = slot_offsets[i];
            let op = &patch.ops[i];
            let ks_fix_ar = ((op.ks & 3) << 6)
                | (if op.fix_mode { 0x20 } else { 0x00 })
                | (op.ar & 0x1f);
            self.write_reg(0x80 + slot, ks_fix_ar);
            let ame_d1r = (if op.am_enable { 0x80 } else { 0x00 }) | (op.d1r & 0x1f);
            self.write_reg(0xa0 + slot, ame_d1r);
            self.write_reg(0x60 + slot, op.tl & 0x7f);
            let dt1_mul = if op.fix_mode {
                ((op.fix_range & 7) << 4) | (op.fix_freq & 0x0f)
            } else {
                ((op.dt1 & 7) << 4) | (op.mul & 0x0f)
            };
            self.write_reg(0x40 + slot, dt1_mul);
            // Alt 0x40 write (bit 7 = 1) sets waveform + fine AND arms preset shadow!
            self.write_reg(0x40 + slot, 0x80 | ((op.waveform & 7) << 4) | (op.fine & 0x0f));
            // Normal 0xC0 write (bit 5 = 0): DT2 + D2R
            self.write_reg(0xc0 + slot, ((op.dt2 & 3) << 6) | (op.d2r & 0x1f));
            // Alt 0xC0 write (bit 5 = 1): EGS + REV (latched into preset shadow 0x160)
            self.write_reg(0xc0 + slot, 0x20 | ((op.eg_shift & 3) << 6) | (op.reverb_rate & 7));
            // 0xE0 write: D1L + RR (latched into preset shadow 0x140 & clears preset flag)
            self.write_reg(0xe0 + slot, ((op.d1l & 0x0f) << 4) | (op.rr & 0x0f));
            i += 1;
        }

        self.write_reg(0x18, patch.lfo_freq);
        self.write_reg(0x19, patch.amd & 0x7f);
        self.write_reg(0x19, 0x80 | (patch.pmd & 0x7f));
        self.write_reg(0x16, patch.lfo2_freq);
        self.write_reg(0x17, patch.amd2 & 0x7f);
        self.write_reg(0x17, 0x80 | (patch.pmd2 & 0x7f));
        let wave_sync = (if patch.lfo2_sync { 0x20 } else { 0x00 })
            | (if patch.lfo_sync { 0x10 } else { 0x00 })
            | ((patch.lfo2_wave & 3) << 2)
            | (patch.lfo_wave & 3);
        self.write_reg(0x1b, wave_sync);
        self.write_reg(0x38 + ch, ((patch.pms & 7) << 4) | (patch.ams & 3));
        self.write_reg(0x38 + ch, 0x80 | ((patch.pms2 & 7) << 4) | (patch.ams2 & 3));
        self.write_reg(
            0x0f,
            (if patch.noise_enable { 0x80 } else { 0x00 }) | (patch.noise_freq & 0x1f),
        );
        let pan_r = if patch.pan_right { 0x80 } else { 0x00 };
        self.write_reg(0x20 + ch, pan_r | ((patch.fb & 7) << 3) | (patch.alg & 7));
        let mono_bit = if patch.pan_left { 0x01 } else { 0x00 };
        self.write_reg(0x30 + ch, (self.regs.regdata[0x30 + channel] & 0xfc) | mono_bit);
    }

    /// Triggers key-on (`gate = true`) or key-off (`gate = false`) on `channel`
    /// at `(kc, kf_reg)` (`hz_to_opz_kc_kf`).
    pub fn set_channel_note(&mut self, channel: usize, kc: u8, kf_reg: u8, gate: bool) {
        if channel >= CHANNEL_COUNT {
            return;
        }
        let ch = channel as u8;
        self.write_reg(0x08, ch);
        self.write_reg(0x28 + ch, kc & 0x7f);
        let mono = self.regs.regdata[0x30 + channel] & 0x01;
        self.write_reg(0x30 + ch, (kf_reg & 0xfc) | mono);
        let base_20 = self.regs.regdata[0x20 + channel] & !0x40;
        self.write_reg(0x20 + ch, base_20 | (if gate { 0x40 } else { 0x00 }));
    }

    #[inline]
    pub fn timer_expired(&mut self, tnum: usize) {
        let mut cb = NoopOpzCallbacks;
        self.timer_expired_with(tnum, &mut cb);
    }

    pub fn timer_expired_with<C: OpzCallbacks>(&mut self, tnum: usize, callbacks: &mut C) {
        if tnum > 1 {
            return;
        }
        if tnum == 0 && self.regs.enable_timer_a() != 0 {
            self.set_reset_status(STATUS_TIMERA, 0, callbacks);
        } else if tnum == 1 && self.regs.enable_timer_b() != 0 {
            self.set_reset_status(STATUS_TIMERB, 0, callbacks);
        }

        if tnum == 0 && self.regs.csm() != 0 {
            let mut ch = 0usize;
            while ch < CHANNEL_COUNT {
                self.channel_keyonoff(ch, 0x0f, KEYON_CSM);
                self.modified_channels |= 1u8 << ch;
                ch += 1;
            }
        }

        self.timer_running[tnum] = false;
        self.update_timer(tnum, true, 0, callbacks);
    }

    pub fn advance_clocks(&mut self, master_clocks: u32) {
        let mut cb = NoopOpzCallbacks;
        self.advance_clocks_with(master_clocks, &mut cb);
    }

    pub fn advance_clocks_with<C: OpzCallbacks>(&mut self, master_clocks: u32, callbacks: &mut C) {
        self.busy_clocks_left = self.busy_clocks_left.saturating_sub(master_clocks);
        let mut remaining=master_clocks;
        while remaining!=0 {
            let mut next=remaining;
            for t in 0..2 {
                if self.timer_running[t] && self.timer_clocks_left[t]>=0 {
                    next=next.min(self.timer_clocks_left[t] as u32);
                }
            }
            for t in 0..2 {
                if self.timer_running[t] && self.timer_clocks_left[t]>=0 {
                    self.timer_clocks_left[t]-=next as i32;
                }
            }
            remaining-=next;
            for t in 0..2 {
                if self.timer_running[t] && self.timer_clocks_left[t]==0 {
                    self.timer_expired_with(t,callbacks);
                }
            }
        }
    }

    /// Generates one native stereo `[left, right]` sample (`55,930.39 Hz` at
    /// `3.579545 MHz`). Reference comparison requires explicit pinned scaling.
    #[inline]
    pub fn generate_sample(&mut self) -> [i32; 2] {
        self.clock_engine(ALL_CHANNELS);
        let mut out = self.output_engine(ALL_CHANNELS);
        if self.ym3012_enabled {
            out[0] = i32::from(roundtrip_ym3012(out[0]));
            out[1] = i32::from(roundtrip_ym3012(out[1]));
        }
        out
    }

    #[inline]
    pub fn generate_sample_timed(&mut self) -> [i32; 2] {
        let out = self.generate_sample();
        let sample_clocks = (OPERATOR_COUNT as u32) * u32::from(self.clock_prescale.max(1));
        self.advance_clocks(sample_clocks);
        out
    }

    pub fn generate(&mut self, output: &mut [[i32; 2]]) {
        let mut i = 0usize;
        while i < output.len() {
            output[i] = self.generate_sample();
            i += 1;
        }
    }

    // ------------------------------------------------------------------------
    // Internal FM engine helpers
    // ------------------------------------------------------------------------

    #[inline]
    fn set_reset_status<C: OpzCallbacks>(&mut self, set: u8, reset: u8, callbacks: &mut C) -> u8 {
        // Note: on OPZ `STATUS_IRQ == 0`, so `m_status` holds only TIMERA/TIMERB bits.
        self.status = (self.status | set) & !(reset | STATUS_BUSY);
        self.check_interrupts(callbacks);
        self.status
    }

    #[inline]
    fn check_interrupts<C: OpzCallbacks>(&mut self, callbacks: &mut C) {
        let old_state = self.irq_state;
        self.irq_state = (self.status & self.irq_mask) != 0;
        if old_state != self.irq_state {
            callbacks.update_irq(self.irq_state);
        }
    }

    fn update_timer<C: OpzCallbacks>(
        &mut self,
        tnum: usize,
        enable: bool,
        delta_clocks: i32,
        callbacks: &mut C,
    ) {
        if enable && !self.timer_running[tnum] {
            let base_period = if tnum == 0 {
                (1024 - self.regs.timer_a_value()) as i32
            } else {
                16 * (256 - self.regs.timer_b_value()) as i32
            };
            let period = base_period + delta_clocks;
            let clocks = period * (OPERATOR_COUNT as i32) * i32::from(self.clock_prescale);
            self.timer_clocks_left[tnum] = clocks;
            self.timer_running[tnum] = true;
            callbacks.set_timer(tnum, clocks);
        } else if !enable {
            self.timer_clocks_left[tnum] = -1;
            self.timer_running[tnum] = false;
            callbacks.set_timer(tnum, -1);
        }
    }

    fn engine_mode_write<C: OpzCallbacks>(&mut self, data: u8, callbacks: &mut C) {
        self.modified_channels = ALL_CHANNELS;
        let _ = self.regs.write(REG_MODE, data);

        let mut reset_mask = 0u8;
        if self.regs.reset_timer_b() != 0 {
            reset_mask |= STATUS_TIMERB;
        }
        if self.regs.reset_timer_a() != 0 {
            reset_mask |= STATUS_TIMERA;
        }
        self.set_reset_status(0, reset_mask, callbacks);

        let delta_b = -i32::from(self.total_clocks & 15);
        self.update_timer(1, self.regs.load_timer_b() != 0, delta_b, callbacks);
        self.update_timer(0, self.regs.load_timer_a() != 0, 0, callbacks);
    }

    fn engine_write<C: OpzCallbacks>(&mut self, regnum: u16, data: u8, callbacks: &mut C) {
        if regnum == REG_MODE {
            self.engine_mode_write(data, callbacks);
            return;
        }
        self.modified_channels = ALL_CHANNELS;
        if let Some((keyon_channel, keyon_opmask)) = self.regs.write(regnum, data) {
            if keyon_channel < CHANNEL_COUNT {
                self.channel_keyonoff(keyon_channel, keyon_opmask, KEYON_NORMAL);
            }
        }
    }

    #[inline]
    fn channel_keyonoff(&mut self, ch: usize, states: u8, kind: u8) {
        let ops = OpzChannel::op_indices(ch);
        let mut i = 0usize;
        while i < 4 {
            self.operators[ops[i]].keyonoff(u32::from((states >> i) & 1), kind);
            i += 1;
        }
    }

    fn clock_engine(&mut self, chanmask: u8) {
        self.total_clocks = self.total_clocks.wrapping_add(1);

        let old_prep = self.prepare_count;
        if self.modified_channels == 0 {
            self.prepare_count = self.prepare_count.wrapping_add(1);
        }
        if self.modified_channels != 0 || old_prep >= 4096 {
            self.active_channels = 0;
            let mut ch = 0usize;
            while ch < CHANNEL_COUNT {
                if ((chanmask >> ch) & 1) != 0 {
                    let ops = OpzChannel::op_indices(ch);
                    let mut active = false;
                    let mut i = 0usize;
                    while i < 4 {
                        if self.operators[ops[i]].prepare(&mut self.regs) {
                            active = true;
                        }
                        i += 1;
                    }
                    if active {
                        self.active_channels |= 1u8 << ch;
                    }
                }
                ch += 1;
            }
            self.modified_channels = 0;
            self.prepare_count = 0;
        }

        self.env_counter = self.env_counter.wrapping_add(1);
        if (self.env_counter & 3) == EG_CLOCK_DIVIDER {
            self.env_counter = self.env_counter.wrapping_add(4 - EG_CLOCK_DIVIDER);
        }

        let lfo_raw_pm = self.regs.clock_noise_and_lfo();

        let mut ch = 0usize;
        while ch < CHANNEL_COUNT {
            if ((chanmask >> ch) & 1) != 0 {
                self.channels[ch].feedback[0] = self.channels[ch].feedback[1];
                self.channels[ch].feedback[1] = self.channels[ch].feedback_in;
                let ops = OpzChannel::op_indices(ch);
                let mut i = 0usize;
                while i < 4 {
                    self.operators[ops[i]].clock(&mut self.regs, self.env_counter, lfo_raw_pm);
                    i += 1;
                }
            }
            ch += 1;
        }
    }

    fn output_engine(&mut self, chanmask: u8) -> [i32; 2] {
        let live_mask = chanmask & self.active_channels;
        let mut output = [0i32; 2];
        let mut ch = 0usize;
        while ch < CHANNEL_COUNT {
            if ((live_mask >> ch) & 1) != 0 {
                self.output_channel_4op(ch, &mut output);
            }
            ch += 1;
        }
        output
    }

    fn output_channel_4op(&mut self, ch: usize, output: &mut [i32; 2]) {
        let ops = OpzChannel::op_indices(ch);
        let am_offset = self.regs.lfo_am_offset(ch);

        let fb = self.regs.ch_feedback(ch);
        let mut opmod: i32 = 0;
        if fb != 0 {
            let sum = i32::from(self.channels[ch].feedback[0])
                + i32::from(self.channels[ch].feedback[1]);
            opmod = sum >> (10 - fb);
        }

        let op0_phase = self.operators[ops[0]].phase_10bit().wrapping_add(opmod as u32);
        let op1value = self.operators[ops[0]].compute_volume(
            self.regs.op_lfo_am_enable(ops[0]),
            op0_phase,
            am_offset,
        );
        self.channels[ch].feedback_in = op1value as i16;

        if self.regs.ch_output_any(ch) == 0 {
            return;
        }

        let algorithm_ops = u32::from(ALGORITHM_OPS[self.regs.ch_algorithm(ch)]);
        let mut opout = [0i16; 8];
        opout[0] = 0;
        opout[1] = op1value as i16;

        opmod = i32::from(opout[bitfield(algorithm_ops, 0, 1) as usize]) >> 1;
        let op1_phase = self.operators[ops[1]].phase_10bit().wrapping_add(opmod as u32);
        opout[2] = self.operators[ops[1]].compute_volume(
            self.regs.op_lfo_am_enable(ops[1]),
            op1_phase,
            am_offset,
        ) as i16;
        opout[5] = opout[1].wrapping_add(opout[2]);

        opmod = i32::from(opout[bitfield(algorithm_ops, 1, 3) as usize]) >> 1;
        let op2_phase = self.operators[ops[2]].phase_10bit().wrapping_add(opmod as u32);
        opout[3] = self.operators[ops[2]].compute_volume(
            self.regs.op_lfo_am_enable(ops[2]),
            op2_phase,
            am_offset,
        ) as i16;
        opout[6] = opout[1].wrapping_add(opout[3]);
        opout[7] = opout[2].wrapping_add(opout[3]);

        let mut result = if self.regs.noise_enable() != 0 && ch == 7 {
            self.operators[ops[3]].compute_noise_volume(
                self.regs.op_lfo_am_enable(ops[3]),
                self.regs.noise_state,
                am_offset,
            )
        } else {
            opmod = i32::from(opout[bitfield(algorithm_ops, 4, 3) as usize]) >> 1;
            let op3_phase = self.operators[ops[3]].phase_10bit().wrapping_add(opmod as u32);
            self.operators[ops[3]].compute_volume(
                self.regs.op_lfo_am_enable(ops[3]),
                op3_phase,
                am_offset,
            )
        };

        let clipmin = -32768i32;
        let clipmax = 32767i32;
        if bitfield(algorithm_ops, 7, 1) != 0 {
            result = (result + i32::from(opout[1])).clamp(clipmin, clipmax);
        }
        if bitfield(algorithm_ops, 8, 1) != 0 {
            result = (result + i32::from(opout[2])).clamp(clipmin, clipmax);
        }
        if bitfield(algorithm_ops, 9, 1) != 0 {
            result = (result + i32::from(opout[3])).clamp(clipmin, clipmax);
        }

        if self.regs.ch_output_0(ch) != 0 {
            output[0] += result;
        }
        if self.regs.ch_output_1(ch) != 0 {
            output[1] += result;
        }
    }
}

// ============================================================================
// Stereo Polyphase Resampler for Full 8-Channel Ym2414Core
// ============================================================================

/// Converts native stereo [`Ym2414Core`] samples (`~55.93 kHz` at `3.579545 MHz`)
/// to any host sample rate using Leviathan's shared 32-tap `polyphase::output_kernel`.
#[derive(Clone, Debug)]
pub struct OpzResampler {
    ring_l: [f32; TAPS],
    ring_r: [f32; TAPS],
    write_pos: u8,
    primed: bool,
    phase_q32: u64,
    master_clock_hz: u32,
}

impl Default for OpzResampler {
    fn default() -> Self {
        Self::new(TX81Z_CLOCK_HZ)
    }
}

impl OpzResampler {
    pub const fn new(master_clock_hz: u32) -> Self {
        Self {
            ring_l: [0.0; TAPS],
            ring_r: [0.0; TAPS],
            write_pos: 0,
            primed: false,
            phase_q32: 0,
            master_clock_hz,
        }
    }

    pub fn reset(&mut self) {
        self.ring_l = [0.0; TAPS];
        self.ring_r = [0.0; TAPS];
        self.write_pos = 0;
        self.primed = false;
        self.phase_q32 = 0;
    }

    #[inline]
    pub fn master_clock_hz(&self) -> u32 {
        self.master_clock_hz
    }

    #[inline]
    pub fn set_master_clock_hz(&mut self, clock_hz: u32) {
        self.master_clock_hz = clock_hz.clamp(500_000, 16_000_000);
    }

    #[inline]
    fn push_frame(&mut self, frame: [i32; 2]) {
        const SCALE: f32 = 1.0_f32 / 32_768.0_f32;
        let idx = usize::from(self.write_pos) & (TAPS - 1);
        self.ring_l[idx] = frame[0] as f32 * SCALE;
        self.ring_r[idx] = frame[1] as f32 * SCALE;
        self.write_pos = (self.write_pos.wrapping_add(1)) & ((TAPS as u8) - 1);
    }

    pub fn next_frame(&mut self, core: &mut Ym2414Core, host_sr: f32) -> [f32; 2] {
        let host = if host_sr.is_finite() {
            host_sr.clamp(8_000.0_f32, 384_000.0_f32)
        } else {
            48_000.0_f32
        };
        let prescale = u32::from(core.clock_prescale().max(1));
        let chip_sr = (self.master_clock_hz.clamp(500_000, 16_000_000) as f32)
            / ((OPERATOR_COUNT as u32 * prescale) as f32);

        if !self.primed {
            // Zero history; never advance the device before host time.
            self.primed = true;
            self.phase_q32 = 0;
        }

        let ratio = (chip_sr as f64) / (host as f64);
        let step_q32 = (ratio * 4_294_967_296.0_f64).max(1.0_f64) as u64;

        let kernel = output_kernel(chip_sr, host);
        let frac_bits = (self.phase_q32 & 0xffff_ffff) as f32 * (1.0_f32 / 4_294_967_296.0_f32);
        let scaled_phase = frac_bits * (PHASES as f32);
        let phase_idx = (scaled_phase as usize).min(PHASES - 1);
        let alpha = scaled_phase - (phase_idx as f32);
        let row0 = &kernel[phase_idx];
        let row1 = &kernel[phase_idx + 1];

        let newest = usize::from(self.write_pos.wrapping_sub(1)) & (TAPS - 1);
        let mut acc_l = 0.0_f32;
        let mut acc_r = 0.0_f32;
        let mut k = 0usize;
        while k < TAPS {
            let tap = row0[k] + alpha * (row1[k] - row0[k]);
            let r_idx = newest.wrapping_sub(k) & (TAPS - 1);
            acc_l += self.ring_l[r_idx] * tap;
            acc_r += self.ring_r[r_idx] * tap;
            k += 1;
        }

        self.phase_q32 = self.phase_q32.wrapping_add(step_q32);
        let whole = (self.phase_q32 >> 32) as usize;
        self.phase_q32 &= 0xffff_ffff;
        let mut n = 0usize;
        while n < whole {
            let s = core.generate_sample_timed();
            self.push_frame(s);
            n += 1;
        }

        [acc_l, acc_r]
    }
}

// ============================================================================
// Clean-Room TX81Z Patches & Compact Per-Lane `Tx81zVoice` (`<= 1024 B`)
// ============================================================================

/// Hardware register parameters for a single YM2414 OPZ operator (`O1`, `O2`, `O3`, `O4`
/// in synthesis order; note TX81Z front-panel LCD numbers these `Op4`, `Op3`, `Op2`, `Op1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpzOperatorPatch {
    pub dt1: u8,
    pub mul: u8,
    pub fine: u8,
    /// OPZ waveform `0..=7` (`0 = W1` sine, `1 = W2` sin^2, `4 = W5` half-period double sine).
    pub waveform: u8,
    pub fix_mode: bool,
    pub fix_range: u8,
    pub fix_freq: u8,
    pub tl: u8,
    pub ks: u8,
    pub ar: u8,
    pub am_enable: bool,
    pub d1r: u8,
    pub dt2: u8,
    pub d2r: u8,
    pub eg_shift: u8,
    pub reverb_rate: u8,
    pub d1l: u8,
    pub rr: u8,
}

impl OpzOperatorPatch {
    pub const fn ratio_op(
        mul: u8,
        fine: u8,
        dt1: u8,
        dt2: u8,
        waveform: u8,
        tl: u8,
        ks: u8,
        ar: u8,
        d1r: u8,
        d2r: u8,
        d1l: u8,
        rr: u8,
        reverb_rate: u8,
    ) -> Self {
        Self {
            dt1,
            mul,
            fine,
            waveform,
            fix_mode: false,
            fix_range: 0,
            fix_freq: 0,
            tl,
            ks,
            ar,
            am_enable: false,
            d1r,
            dt2,
            d2r,
            eg_shift: 0,
            reverb_rate,
            d1l,
            rr,
        }
    }
}

impl Default for OpzOperatorPatch {
    fn default() -> Self {
        Self::ratio_op(1, 0, 0, 0, 0, 0, 1, 31, 8, 0, 2, 10, 0)
    }
}

/// Complete 1-channel YM2414 OPZ patch (zero copyrighted factory ROM dumps;
/// supports all 8 waveforms, dual LFOs, fixed-frequency percussion, and `EG_REVERB`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpzChannelPatch {
    pub alg: u8,
    pub fb: u8,
    /// OPZ mono/both-output enable (not independent left-only panning).
    pub pan_left: bool,
    /// Right-output enable when mono/both is disabled.
    pub pan_right: bool,
    pub pms: u8,
    pub ams: u8,
    pub lfo_freq: u8,
    pub amd: u8,
    pub pmd: u8,
    pub lfo_wave: u8,
    pub lfo_sync: bool,
    pub pms2: u8,
    pub ams2: u8,
    pub lfo2_freq: u8,
    pub amd2: u8,
    pub pmd2: u8,
    pub lfo2_wave: u8,
    pub lfo2_sync: bool,
    pub noise_enable: bool,
    pub noise_freq: u8,
    /// Synthesis order `[O1 (FB), O2, O3, O4 (Carrier)]` (TX81Z LCD `[Op4, Op3, Op2, Op1]`).
    pub ops: [OpzOperatorPatch; 4],
}

impl OpzChannelPatch {
    /// Validate raw register widths before accepting a persisted tone.
    pub fn is_valid(&self) -> bool {
        self.alg<=7 && self.fb<=7 && self.pms<=7 && self.ams<=3
            && self.amd<=127 && self.pmd<=127 && self.lfo_wave<=3
            && self.pms2<=7 && self.ams2<=3 && self.amd2<=127 && self.pmd2<=127
            && self.lfo2_wave<=3 && self.noise_freq<=31
            && self.ops.iter().all(|o| o.dt1<=7 && o.mul<=15 && o.fine<=15
                && o.waveform<=7 && o.fix_range<=7 && o.fix_freq<=15 && o.tl<=127
                && o.ks<=3 && o.ar<=31 && o.d1r<=31 && o.dt2<=3 && o.d2r<=31
                && o.eg_shift<=3 && o.reverb_rate<=7 && o.d1l<=15 && o.rr<=15)
    }
}
impl Default for OpzChannelPatch {
    fn default() -> Self {
        Tx81zCleanPreset::SubWave5Bass.patch()
    }
}

/// Eight original clean-room authored TX81Z-style patches showcasing OPZ hardware
/// features (8 waveforms, `alg = 1` sub-harmonic `W5` bass, dual-LFO Reese chorus,
/// fixed-frequency transient click, and `-18 dB` pseudo-reverb).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Tx81zCleanPreset {
    /// Alg 1 (`(O1_fb + O2_w5) -> O3 -> O4`): punchy house/jungle FM bass with
    /// OPZ Waveform 5 (`waveform = 4`) at `0.5x` (`mul = 0`) on `O2`.
    SubWave5Bass = 0,
    /// Alg 4 dual-carrier detuned `W2`/`W4` (`sin^2` / half-`sin^2`) dark Jungle Reese.
    DarksideReese = 1,
    /// Alg 4 hollow UK garage / hardcore woody `2.0x` square-ish FM bass (`W3`).
    HollowGarageSub = 2,
    /// Alg 3 metallic tubular chime with `DT2` tritone/fourth + OPZ `Reverb` tail.
    MetallicReverbBell = 3,
    /// Alg 7 4-carrier parallel minor-chord rave organ (`W2` + `W5` upper harmonics).
    RaveChordStab = 4,
    /// Alg 4 pure sub-bass with Fixed-Frequency (`192 Hz`) woody percussive knock.
    FixedKnockSub = 5,
    /// Alg 2 squelchy vocal-formant `W8` (`waveform = 7`) acid FM lead.
    FormantWave8Lead = 6,
    /// Alg 5 metallic FM cyber-snare / percussion hit with fast pitch-bite decay.
    CyberFmPerc = 7,
}

impl Tx81zCleanPreset {
    #[inline]
    pub const fn from_index(idx: usize) -> Self {
        match idx & 7 {
            0 => Self::SubWave5Bass,
            1 => Self::DarksideReese,
            2 => Self::HollowGarageSub,
            3 => Self::MetallicReverbBell,
            4 => Self::RaveChordStab,
            5 => Self::FixedKnockSub,
            6 => Self::FormantWave8Lead,
            _ => Self::CyberFmPerc,
        }
    }

    pub const fn patch(self) -> OpzChannelPatch {
        let base = OpzChannelPatch {
            alg: 1,
            fb: 5,
            pan_left: true,
            pan_right: true,
            pms: 0,
            ams: 0,
            lfo_freq: 0x68,
            amd: 0,
            pmd: 0,
            lfo_wave: 2,
            lfo_sync: false,
            pms2: 0,
            ams2: 0,
            lfo2_freq: 0x52,
            amd2: 0,
            pmd2: 0,
            lfo2_wave: 2,
            lfo2_sync: false,
            noise_enable: false,
            noise_freq: 0,
            ops: [
                OpzOperatorPatch::ratio_op(1, 0, 0, 0, 0, 0, 1, 31, 10, 0, 2, 9, 0),
                OpzOperatorPatch::ratio_op(1, 0, 0, 0, 0, 0, 1, 31, 10, 0, 2, 9, 0),
                OpzOperatorPatch::ratio_op(1, 0, 0, 0, 0, 0, 1, 31, 10, 0, 2, 9, 0),
                OpzOperatorPatch::ratio_op(1, 0, 0, 0, 0, 0, 1, 31, 10, 0, 2, 9, 0),
            ],
        };
        match self {
            Self::SubWave5Bass => OpzChannelPatch {
                // Alg 1: (O1_fb + O2) -> O3 -> O4.
                // O1: 1.0x sine w/ feedback bite; O2: 0.5x (`mul=0`) Waveform 5 (`wf=4`) sub-growl;
                // O3: 1.0x snappy envelope shaper; O4: 1.0x punchy bass carrier!
                alg: 1,
                fb: 6,
                ops: [
                    OpzOperatorPatch::ratio_op(2, 0, 3, 0, 0, 29, 2, 31, 16, 4, 8, 10, 0),
                    OpzOperatorPatch::ratio_op(0, 0, 0, 0, 4, 24, 1, 31, 13, 2, 5, 10, 0),
                    OpzOperatorPatch::ratio_op(1, 0, 7, 0, 0, 19, 2, 31, 14, 2, 4, 10, 0),
                    OpzOperatorPatch::ratio_op(1, 0, 0, 0, 0, 0, 1, 31, 9, 1, 1, 10, 6),
                ],
                ..base
            },
            Self::DarksideReese => OpzChannelPatch {
                alg: 4,
                fb: 6,
                pms: 2,
                pmd: 22,
                lfo_freq: 0x62,
                pms2: 2,
                pmd2: 16,
                lfo2_freq: 0x55,
                ops: [
                    OpzOperatorPatch::ratio_op(1, 0, 3, 0, 1, 22, 0, 24, 6, 0, 1, 8, 6),
                    OpzOperatorPatch::ratio_op(1, 0, 2, 0, 1, 4, 0, 26, 4, 0, 1, 8, 6),
                    OpzOperatorPatch::ratio_op(1, 1, 5, 0, 3, 20, 0, 23, 6, 0, 1, 8, 6),
                    OpzOperatorPatch::ratio_op(1, 0, 6, 0, 0, 0, 0, 26, 4, 0, 1, 8, 6),
                ],
                ..base
            },
            Self::HollowGarageSub => OpzChannelPatch {
                alg: 4,
                fb: 3,
                ops: [
                    OpzOperatorPatch::ratio_op(2, 0, 0, 0, 0, 23, 2, 31, 17, 5, 9, 10, 0),
                    OpzOperatorPatch::ratio_op(1, 0, 1, 0, 2, 3, 1, 31, 11, 2, 3, 9, 6),
                    OpzOperatorPatch::ratio_op(3, 0, 4, 0, 4, 34, 2, 31, 21, 8, 12, 11, 0),
                    OpzOperatorPatch::ratio_op(0, 8, 0, 0, 0, 0, 1, 31, 9, 1, 1, 9, 6),
                ],
                ..base
            },
            Self::MetallicReverbBell => OpzChannelPatch {
                alg: 3,
                fb: 5,
                ops: [
                    OpzOperatorPatch::ratio_op(3, 4, 2, 2, 6, 26, 1, 31, 13, 3, 6, 9, 6),
                    OpzOperatorPatch::ratio_op(1, 0, 0, 1, 1, 22, 1, 31, 11, 2, 5, 9, 6),
                    OpzOperatorPatch::ratio_op(5, 0, 5, 3, 4, 28, 2, 31, 16, 5, 9, 10, 5),
                    OpzOperatorPatch::ratio_op(1, 0, 0, 0, 0, 0, 1, 31, 10, 2, 4, 11, 5),
                ],
                ..base
            },
            Self::RaveChordStab => OpzChannelPatch {
                alg: 7,
                fb: 6,
                ops: [
                    OpzOperatorPatch::ratio_op(1, 0, 2, 0, 1, 6, 1, 31, 12, 2, 4, 9, 6),
                    OpzOperatorPatch::ratio_op(1, 3, 0, 0, 2, 7, 1, 31, 12, 2, 4, 9, 6),
                    OpzOperatorPatch::ratio_op(1, 8, 5, 0, 4, 8, 1, 31, 13, 2, 4, 9, 6),
                    OpzOperatorPatch::ratio_op(2, 0, 0, 0, 1, 9, 1, 31, 14, 3, 5, 9, 6),
                ],
                ..base
            },
            Self::FixedKnockSub => {
                let mut knock = OpzOperatorPatch::ratio_op(1, 0, 0, 0, 5, 18, 0, 31, 24, 12, 15, 14, 0);
                knock.fix_mode = true;
                knock.fix_range = 0;
                knock.fix_freq = 12; // nominal 192 Hz (range 0), independent of note
                OpzChannelPatch {
                    alg: 4,
                    fb: 4,
                    ops: [
                        knock,
                        OpzOperatorPatch::ratio_op(1, 0, 0, 0, 2, 6, 1, 31, 20, 8, 10, 11, 0),
                        OpzOperatorPatch::ratio_op(2, 0, 0, 0, 1, 28, 1, 31, 15, 3, 8, 10, 0),
                        OpzOperatorPatch::ratio_op(1, 0, 0, 0, 0, 0, 0, 31, 8, 1, 1, 9, 6),
                    ],
                    ..base
                }
            }
            Self::FormantWave8Lead => OpzChannelPatch {
                alg: 2,
                fb: 6,
                pms: 3,
                pmd: 18,
                lfo_freq: 0x84,
                lfo_sync: true,
                ops: [
                    OpzOperatorPatch::ratio_op(4, 0, 2, 0, 7, 21, 2, 31, 12, 2, 4, 10, 6),
                    OpzOperatorPatch::ratio_op(3, 0, 6, 0, 5, 23, 2, 31, 14, 3, 5, 10, 6),
                    OpzOperatorPatch::ratio_op(2, 0, 0, 0, 7, 17, 1, 31, 11, 2, 3, 10, 6),
                    OpzOperatorPatch::ratio_op(1, 0, 0, 0, 1, 0, 1, 31, 8, 1, 1, 10, 6),
                ],
                ..base
            },
            Self::CyberFmPerc => {
                let mut click = OpzOperatorPatch::ratio_op(1, 0, 0, 0, 6, 12, 0, 31, 23, 14, 15, 13, 0);
                click.fix_mode = true;
                click.fix_range = 4;
                click.fix_freq = 11;
                OpzChannelPatch {
                    alg: 5,
                    fb: 7,
                    ops: [
                        click,
                        OpzOperatorPatch::ratio_op(1, 0, 0, 1, 3, 6, 0, 31, 18, 10, 15, 12, 6),
                        OpzOperatorPatch::ratio_op(2, 0, 0, 2, 5, 8, 0, 31, 20, 12, 15, 12, 6),
                        OpzOperatorPatch::ratio_op(0, 8, 0, 0, 0, 2, 0, 31, 16, 8, 15, 11, 5),
                    ],
                    ..base
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpzVoiceRegs {
    alg_fb: u8,       // (fb << 3) | alg
    kc: u8,
    kf: u8,
    pms_ams: u8,      // (pms << 4) | ams
    pms2_ams2: u8,    // (pms2 << 4) | ams2
    lfo_freq: u8,
    amd: u8,
    pmd: u8,
    lfo2_freq: u8,
    amd2: u8,
    pmd2: u8,
    wave_sync: u8,    // (lfo2_sync<<5) | (lfo_sync<<4) | (lfo2_wave<<2) | lfo_wave
    dt1_mul: [u8; 4], // or (fix_range << 4) | fix_freq when fix_mode
    wf_fine: [u8; 4], // (waveform << 4) | fine
    tl: [u8; 4],
    ks_fix_ar: [u8; 4],
    ame_d1r: [u8; 4],
    dt2_d2r: [u8; 4],
    egs_rev: [u8; 4],
    d1l_rr: [u8; 4],
}

impl OpzVoiceRegs {
    const fn empty() -> Self {
        Self {
            alg_fb: 0xff,
            kc: 0xff,
            kf: 0xff,
            pms_ams: 0,
            pms2_ams2: 0,
            lfo_freq: 0,
            amd: 0,
            pmd: 0,
            lfo2_freq: 0,
            amd2: 0,
            pmd2: 0,
            wave_sync: 0,
            dt1_mul: [1; 4],
            wf_fine: [0; 4],
            tl: [127; 4],
            ks_fix_ar: [31; 4],
            ame_d1r: [0; 4],
            dt2_d2r: [0; 4],
            egs_rev: [0; 4],
            d1l_rr: [15; 4],
        }
    }
    #[inline] fn alg(&self) -> u8 { self.alg_fb & 7 }
    #[inline] fn fb(&self) -> u8 { (self.alg_fb >> 3) & 7 }
    #[inline] fn pms(&self) -> u8 { (self.pms_ams >> 4) & 7 }
    #[inline] fn ams(&self) -> u8 { self.pms_ams & 3 }
    #[inline] fn pms2(&self) -> u8 { (self.pms2_ams2 >> 4) & 7 }
    #[inline] fn ams2(&self) -> u8 { self.pms2_ams2 & 3 }
    #[inline] fn lfo_wave(&self) -> u8 { self.wave_sync & 3 }
    #[inline] fn lfo2_wave(&self) -> u8 { (self.wave_sync >> 2) & 3 }
    #[inline] fn lfo_sync(&self) -> bool { (self.wave_sync & 0x10) != 0 }
    #[inline] fn lfo2_sync(&self) -> bool { (self.wave_sync & 0x20) != 0 }
}

/// Compact (`<= 1024 B`) single-channel 4-operator Yamaha YM2414 (TX81Z) voice
/// for Leviathan's opt-in `FM4` lanes.
///
/// Executes the integer OPZ synthesis pipeline at `55,930.39 Hz` (all 8 OPZ
/// waveforms, dual LFOs, fixed-frequency operators, 5-stage `EG_REVERB`, and
/// `YM3012` floating-point DAC quantization) and resamples to host rate via
/// `polyphase::output_kernel`, draining all `32` FIR taps before idling.
#[derive(Clone, Debug)]
pub struct Tx81zVoice {
    ops: [OpzOperator; 4],
    chan: OpzChannel,
    regs: OpzVoiceRegs,
    custom_patch: Option<OpzChannelPatch>,
    phase_substep: [u16; 4],
    env_counter: u32,
    lfo_counter: [u32; 2],
    noise_lfsr: u32,
    lfo_am: [u8; 2],
    lfo_noise_table: [i16; LFO_WAVEFORM_LENGTH],
    noise_counter: u8,
    noise_state: u8,
    noise_enable: bool,
    noise_freq: u8,
    dirty: bool,
    active: bool,
    key_held: bool,
    ym3012_enabled: bool,
    silent_pushed: u8,
    primed: bool,
    write_pos: u8,
    ring: [f32; TAPS],
    phase_q32: u64,
    velocity_tl_atten: u8,
}

const _: () = assert!(core::mem::size_of::<Tx81zVoice>() <= 1024);

impl Default for Tx81zVoice {
    fn default() -> Self {
        Self::new()
    }
}

impl Tx81zVoice {
    pub const fn new() -> Self {
        Self {
            ops: [
                OpzOperator::new(0, 0),
                OpzOperator::new(0, 16),
                OpzOperator::new(0, 8),
                OpzOperator::new(0, 24),
            ],
            chan: OpzChannel::new(),
            regs: OpzVoiceRegs::empty(),
            custom_patch: None,
            phase_substep: [0; 4],
            env_counter: 0,
            lfo_counter: [0, 0],
            noise_lfsr: 1,
            lfo_am: [0, 0],
            lfo_noise_table: [0; LFO_WAVEFORM_LENGTH],
            noise_counter: 0,
            noise_state: 0,
            noise_enable: false,
            noise_freq: 0,
            dirty: true,
            active: false,
            key_held: false,
            ym3012_enabled: true,
            silent_pushed: TAPS as u8,
            primed: false,
            write_pos: 0,
            ring: [0.0; TAPS],
            phase_q32: 0,
            velocity_tl_atten: 0,
        }
    }

    pub fn reset(&mut self) {
        let patch = self.custom_patch;
        let ym3012 = self.ym3012_enabled;
        *self = Self::new();
        self.custom_patch = patch;
        self.ym3012_enabled = ym3012;
    }

    #[inline]
    pub fn set_patch(&mut self, patch: Option<OpzChannelPatch>) {
        if self.custom_patch != patch {
            self.custom_patch = patch;
            self.dirty = true;
        }
    }

    #[inline]
    pub fn patch(&self) -> Option<OpzChannelPatch> {
        self.custom_patch
    }

    #[inline]
    pub fn set_ym3012_enabled(&mut self, enabled: bool) {
        self.ym3012_enabled = enabled;
    }

    #[inline]
    pub fn is_idle(&self) -> bool {
        !self.active && self.silent_pushed >= (TAPS as u8)
    }

    fn cache_single_op(&self, idx: usize) -> OpzOpDataCache {
        let dt1_mul = self.regs.dt1_mul[idx];
        let wf_fine = self.regs.wf_fine[idx];
        let ks_fix_ar = self.regs.ks_fix_ar[idx];
        let ame_d1r = self.regs.ame_d1r[idx];
        let dt2_d2r = self.regs.dt2_d2r[idx];
        let egs_rev = self.regs.egs_rev[idx];
        let d1l_rr = self.regs.d1l_rr[idx];
        let fix_mode = (ks_fix_ar & 0x20) != 0;

        let mut cache = OpzOpDataCache::new();
        cache.waveform = (wf_fine >> 4) & 7;

        let block_freq = (u32::from(self.regs.kc & 0x7f) << 6) | u32::from(self.regs.kf >> 2);
        cache.block_freq = block_freq as u16;
        let keycode = bitfield(block_freq, 8, 5);
        cache.detune = detune_adjustment(u32::from((dt1_mul >> 4) & 7), keycode) as i8;

        let mut mul = u32::from(dt1_mul & 0x0f) << 4;
        if mul == 0 {
            mul = 0x08;
        }
        mul |= u32::from(wf_fine & 0x0f);
        cache.multiple = mul as u8;

        if !fix_mode
            && (self.regs.pmd == 0 || self.regs.pms() == 0)
            && (self.regs.pmd2 == 0 || self.regs.pms2() == 0)
        {
            let delta = DETUNE2_DELTA[usize::from((dt2_d2r >> 6) & 3)];
            let mut ps = opz_key_code_to_phase_step(block_freq, delta);
            ps = ps.wrapping_add(i32::from(cache.detune) as u32);
            cache.phase_step = (ps.wrapping_mul(u32::from(cache.multiple))) >> 4;
        } else {
            cache.phase_step = PHASE_STEP_DYNAMIC;
        }

        cache.total_level = (u32::from(self.regs.tl[idx] & 0x7f) << 3) as u16;
        let mut sl = u32::from((d1l_rr >> 4) & 0x0f);
        sl |= (sl + 1) & 0x10;
        cache.eg_sustain = (sl << 5) as u16;

        let ksrval = keycode >> (u32::from((ks_fix_ar >> 6) & 3) ^ 3);
        let ar = effective_rate(u32::from(ks_fix_ar & 0x1f) * 2, ksrval);
        let d1r = effective_rate(u32::from(ame_d1r & 0x1f) * 2, ksrval);
        let d2r = effective_rate(u32::from(dt2_d2r & 0x1f) * 2, ksrval);
        let rr = effective_rate(u32::from(d1l_rr & 0x0f) * 4 + 2, ksrval);
        let mut rev_rate = rr;
        let rev = u32::from(egs_rev & 7);
        if rev != 0 {
            let cand = effective_rate(rev * 4 + 2, ksrval);
            if cand < rev_rate {
                rev_rate = cand;
            }
        }
        cache.eg_rate = [ar, d1r, d2r, rr, rev_rate];
        cache.eg_shift = if idx == 0 { 0 } else { (egs_rev >> 6) & 3 };
        cache
    }

    #[inline]
    fn compute_dynamic_step(&mut self, idx: usize, lfo_raw_pm: i32) -> u32 {
        let dt1_mul = self.regs.dt1_mul[idx];
        let wf_fine = self.regs.wf_fine[idx];
        let ks_fix_ar = self.regs.ks_fix_ar[idx];
        let dt2_d2r = self.regs.dt2_d2r[idx];
        let cache = &self.ops[idx].cache;
        if (ks_fix_ar & 0x20) != 0 {
            let mut freq = u32::from(dt1_mul & 0x0f) << 4;
            if freq == 0 {
                freq = 8;
            }
            freq |= u32::from(wf_fine & 0x0f);
            freq <<= u32::from((dt1_mul >> 4) & 7);
            fixed_phase_step(freq,&mut self.phase_substep[idx],FixedFrequencyScale::NominalHz)
        } else {
            let mut delta = DETUNE2_DELTA[usize::from((dt2_d2r >> 6) & 3)];
            let pms1 = u32::from(self.regs.pms());
            if pms1 != 0 {
                let raw0 = i32::from(lfo_raw_pm as i8);
                delta += if pms1 < 6 {
                    raw0 >> (6 - pms1)
                } else {
                    raw0 << (pms1 - 5)
                };
            }
            let pms2 = u32::from(self.regs.pms2());
            if pms2 != 0 {
                let raw1 = i32::from((lfo_raw_pm >> 8) as i8);
                delta += if pms2 < 6 {
                    raw1 >> (6 - pms2)
                } else {
                    raw1 << (pms2 - 5)
                };
            }
            let mut ps = opz_key_code_to_phase_step(u32::from(cache.block_freq), delta);
            ps = ps.wrapping_add(i32::from(cache.detune) as u32);
            (ps.wrapping_mul(u32::from(cache.multiple))) >> 4
        }
    }

    fn clock_single_lfo(&mut self) -> i32 {
        let mut rep = 0;
        while rep < 2 {
            self.noise_lfsr <<= 1;
            let b17 = (self.noise_lfsr >> 17) & 1;
            let b14 = (self.noise_lfsr >> 14) & 1;
            self.noise_lfsr |= b17 ^ b14 ^ 1;
            let old=self.noise_counter;
            self.noise_counter=self.noise_counter.wrapping_add(1);
            if old>=self.noise_freq {self.noise_counter=0;self.noise_state=((self.noise_lfsr>>17)&1) as u8;}
            rep += 1;
        }

        let rates = [u32::from(self.regs.lfo_freq), u32::from(self.regs.lfo2_freq)];
        let waves = [
            usize::from(self.regs.lfo_wave()),
            usize::from(self.regs.lfo2_wave()),
        ];
        let amds = [
            u32::from(self.regs.amd & 0x7f),
            u32::from(self.regs.amd2 & 0x7f),
        ];
        let pmds = [
            i32::from(self.regs.pmd & 0x7f),
            i32::from(self.regs.pmd2 & 0x7f),
        ];

        let lfo_noise = bitfield(self.noise_lfsr, 17, 8) as u16;
        let packed_noise = (lfo_noise | (lfo_noise << 8)) as i16;

        let mut indices=[0usize;2];
        for j in 0..2{
            let r=rates[j];
            self.lfo_counter[j]=self.lfo_counter[j].wrapping_add((0x10|bitfield(r,0,4))<<bitfield(r,4,4));
            indices[j]=bitfield(self.lfo_counter[j],22,8) as usize;
            self.lfo_noise_table[(indices[j]+1)&0xff]=packed_noise;
        }
        let mut pms_out=[0i32;2];
        for j in 0..2{
            let ampm=if waves[j]<3{i32::from(LFO_STATIC_WAVEFORMS[waves[j]][indices[j]])}
                else{i32::from(self.lfo_noise_table[indices[j]])};
            self.lfo_am[j]=(((ampm&0xff) as u32*amds[j])>>7) as u8;
            pms_out[j]=((ampm>>8)*pmds[j])>>7;
        }

        (pms_out[0] & 0xff) | (pms_out[1] << 8)
    }

    fn step_native_chip(&mut self) -> i32 {
        if self.dirty {
            let mut active = false;
            let mut i = 0usize;
            while i < 4 {
                self.ops[i].cache = self.cache_single_op(i);
                self.ops[i].clock_keystate(u8::from(self.ops[i].keyon_live != 0));
                if self.ops[i].env_state != OpzEnvelopeState::Reverb
                    || self.ops[i].env_attenuation < EG_QUIET
                {
                    active = true;
                }
                i += 1;
            }
            self.active = active;
            self.dirty = false;
        }

        self.env_counter = self.env_counter.wrapping_add(1);
        if (self.env_counter & 3) == EG_CLOCK_DIVIDER {
            self.env_counter = self.env_counter.wrapping_add(4 - EG_CLOCK_DIVIDER);
        }

        let lfo_raw_pm = self.clock_single_lfo();

        self.chan.feedback[0] = self.chan.feedback[1];
        self.chan.feedback[1] = self.chan.feedback_in;

        let mut any_live = false;
        let mut i = 0usize;
        while i < 4 {
            if (self.env_counter & 3) == 0 {
                self.ops[i].clock_envelope(self.env_counter >> 2);
            }
            let ps = if self.ops[i].cache.phase_step == PHASE_STEP_DYNAMIC {
                self.compute_dynamic_step(i, lfo_raw_pm)
            } else {
                self.ops[i].cache.phase_step
            };
            self.ops[i].phase = self.ops[i].phase.wrapping_add(ps);
            if self.ops[i].env_state != OpzEnvelopeState::Reverb
                || self.ops[i].env_attenuation <= EG_QUIET
                || (i==3 && self.noise_enable && self.ops[i].envelope_attenuation(false,0)<0x3ff)
            {
                any_live = true;
            }
            i += 1;
        }
        self.active = any_live;
        if !self.active && !self.key_held {
            self.chan.feedback_in = 0;
            return 0;
        }

        let mut am_offset = 0u32;
        let ams1 = self.regs.ams();
        if ams1 != 0 {
            am_offset = u32::from(self.lfo_am[0]) << (ams1 - 1);
        }
        let ams2 = self.regs.ams2();
        if ams2 != 0 {
            am_offset += u32::from(self.lfo_am[1]) << (ams2 - 1);
        }

        let fb = u32::from(self.regs.fb());
        let mut opmod: i32 = 0;
        if fb != 0 {
            let sum = i32::from(self.chan.feedback[0]) + i32::from(self.chan.feedback[1]);
            opmod = sum >> (10 - fb);
        }

        let op0_phase = self.ops[0].phase_10bit().wrapping_add(opmod as u32);
        let op1val = self.ops[0].compute_volume((self.regs.ame_d1r[0] & 0x80) != 0, op0_phase, am_offset);
        self.chan.feedback_in = op1val as i16;

        let alg_ops = u32::from(ALGORITHM_OPS[usize::from(self.regs.alg())]);
        let mut opout = [0i16; 8];
        opout[1] = op1val as i16;

        opmod = i32::from(opout[bitfield(alg_ops, 0, 1) as usize]) >> 1;
        let op1_phase = self.ops[1].phase_10bit().wrapping_add(opmod as u32);
        opout[2] = self.ops[1]
            .compute_volume((self.regs.ame_d1r[1] & 0x80) != 0, op1_phase, am_offset) as i16;
        opout[5] = opout[1].wrapping_add(opout[2]);

        opmod = i32::from(opout[bitfield(alg_ops, 1, 3) as usize]) >> 1;
        let op2_phase = self.ops[2].phase_10bit().wrapping_add(opmod as u32);
        opout[3] = self.ops[2]
            .compute_volume((self.regs.ame_d1r[2] & 0x80) != 0, op2_phase, am_offset) as i16;
        opout[6] = opout[1].wrapping_add(opout[3]);
        opout[7] = opout[2].wrapping_add(opout[3]);

        opmod = i32::from(opout[bitfield(alg_ops, 4, 3) as usize]) >> 1;
        let op3_phase = self.ops[3].phase_10bit().wrapping_add(opmod as u32);
        // Explicit compact noise selection treats the lane as virtual channel 7.
        let mut result = if self.noise_enable {
            self.ops[3].compute_noise_volume((self.regs.ame_d1r[3]&0x80)!=0,self.noise_state,am_offset)
        }else{self.ops[3].compute_volume((self.regs.ame_d1r[3]&0x80)!=0,op3_phase,am_offset)};

        if bitfield(alg_ops, 7, 1) != 0 {
            result = (result + i32::from(opout[1])).clamp(-32768, 32767);
        }
        if bitfield(alg_ops, 8, 1) != 0 {
            result = (result + i32::from(opout[2])).clamp(-32768, 32767);
        }
        if bitfield(alg_ops, 9, 1) != 0 {
            result = (result + i32::from(opout[3])).clamp(-32768, 32767);
        }

        if self.ym3012_enabled {
            i32::from(roundtrip_ym3012(result))
        } else {
            result
        }
    }

    fn sync_from_lock(&mut self, hz: f32, lock: &SoundLock, raw_lock: &SoundLock, trig_vel: Option<f32>) {
        if let Some(vel) = trig_vel {
            let v = if vel.is_finite() {
                vel.clamp(0.0, 1.0)
            } else {
                0.8
            };
            self.velocity_tl_atten = ((1.0 - v) * 26.0) as u8;
        }

        let (kc, kf) = hz_to_opz_kc_kf(hz);
        // Explicit patches own all register values; macro mapping is only
        // for the deliberately selected non-custom preset mode.
        let no_locks=SoundLock::default();
        let raw_lock=if self.custom_patch.is_some(){&no_locks}else{raw_lock};

        // Select base patch: either explicit custom_patch or P3-indexed clean-room TX81Z bank!
        let p0 = lock_param(lock, 0, 0.35).clamp(0.0, 1.0); // Decay / Reverb tail
        let p1 = lock_param(lock, 1, 0.50).clamp(0.0, 1.0); // Modulator Bright (TL offset)
        let p2 = lock_param(lock, 2, 0.50).clamp(0.0, 1.0); // Feedback Growl
        let p3 = lock_param(lock, 3, 0.00).clamp(0.0, 1.0); // Clean-room TX81Z preset index (0..7)
        let p4 = lock_param(lock, 4, 0.50).clamp(0.0, 1.0); // Modulator OPZ Waveform override
        let p5 = lock_param(lock, 5, 0.35).clamp(0.0, 1.0); // Modulator Snappiness (D1R)
        let p6 = lock_param(lock, 6, 0.00).clamp(0.0, 1.0); // Dual LFO chorus / vibrato
        let p7 = lock_param(lock, 7, 0.20).clamp(0.0, 1.0); // Algorithm / Pseudo-reverb

        let base = match self.custom_patch {
            Some(cp) => cp,
            None => {
                let idx = if ((raw_lock.mask >> 3) & 1) != 0 {
                    ((p3 * 7.99) as usize).min(7)
                } else {
                    0 // Default to SubWave5Bass ("Lately"-inspired W5 0.5x bass!)
                };
                Tx81zCleanPreset::from_index(idx).patch()
            }
        };

        self.noise_enable=base.noise_enable;
        self.noise_freq=base.noise_freq&31;
        let alg = if ((raw_lock.mask >> 7) & 1) != 0 {
            ((p7 * 7.99) as u8).min(7)
        } else {
            base.alg & 7
        };
        let fb = if ((raw_lock.mask >> 2) & 1) != 0 {
            ((p2 * 7.99) as u8).min(7)
        } else {
            base.fb & 7
        };

        let alg_bits = u32::from(ALGORITHM_OPS[usize::from(alg)]);
        let is_carrier = [
            bitfield(alg_ops_mask(alg_bits), 0, 1) != 0,
            bitfield(alg_ops_mask(alg_bits), 1, 1) != 0,
            bitfield(alg_ops_mask(alg_bits), 2, 1) != 0,
            true,
        ];

        // Bright offset on modulators: p1 = 0.5 is neutral; p1 -> 1.0 boosts mod index (+18 TL steps louder)
        let mod_tl_delta = ((0.5 - p1) * 36.0) as i16;
        let rr_target = (13.0 - p0 * 9.0).clamp(2.0, 15.0) as u8;
        let rev_target = if p0 > 0.65 { 5u8 } else { 0u8 };

        let mut ops = base.ops;
        let mut i = 0usize;
        while i < 4 {
            if is_carrier[i] {
                ops[i].tl = ops[i].tl.saturating_add(self.velocity_tl_atten).min(127);
                if ((raw_lock.mask >> 0) & 1) != 0 {
                    ops[i].rr = rr_target;
                    ops[i].reverb_rate = rev_target;
                }
            } else {
                if raw_lock.has_param(1) {
                    ops[i].tl=(i16::from(ops[i].tl)+mod_tl_delta).clamp(0,127) as u8;
                }
                if ((raw_lock.mask >> 4) & 1) != 0 && i == 1 {
                    ops[i].waveform = ((p4 * 7.99) as u8).min(7);
                }
                if ((raw_lock.mask >> 5) & 1) != 0 {
                    ops[i].d1r = (22.0 - p5 * 18.0).clamp(2.0, 31.0) as u8;
                }
            }
            i += 1;
        }

        let (pms, pmd, pms2, pmd2) = if ((raw_lock.mask >> 6) & 1) != 0 && p6 > 0.02 {
            (2, (p6 * 48.0) as u8, 2, (p6 * 32.0) as u8)
        } else {
            (base.pms, base.pmd, base.pms2, base.pmd2)
        };

        let mut dt1_mul = [0u8; 4];
        let mut wf_fine = [0u8; 4];
        let mut tl = [0u8; 4];
        let mut ks_fix_ar = [0u8; 4];
        let mut ame_d1r = [0u8; 4];
        let mut dt2_d2r = [0u8; 4];
        let mut egs_rev = [0u8; 4];
        let mut d1l_rr = [0u8; 4];
        let mut k = 0usize;
        while k < 4 {
            let o = &ops[k];
            dt1_mul[k] = if o.fix_mode {
                ((o.fix_range & 7) << 4) | (o.fix_freq & 0x0f)
            } else {
                ((o.dt1 & 7) << 4) | (o.mul & 0x0f)
            };
            wf_fine[k] = ((o.waveform & 7) << 4) | (o.fine & 0x0f);
            tl[k] = o.tl & 0x7f;
            ks_fix_ar[k] = ((o.ks & 3) << 6) | (if o.fix_mode { 0x20 } else { 0x00 }) | (o.ar & 0x1f);
            ame_d1r[k] = (if o.am_enable { 0x80 } else { 0x00 }) | (o.d1r & 0x1f);
            dt2_d2r[k] = ((o.dt2 & 3) << 6) | (o.d2r & 0x1f);
            egs_rev[k] = ((o.eg_shift & 3) << 6) | (o.reverb_rate & 7);
            d1l_rr[k] = ((o.d1l & 0x0f) << 4) | (o.rr & 0x0f);
            k += 1;
        }
        let next = OpzVoiceRegs {
            alg_fb: ((fb & 7) << 3) | (alg & 7),
            kc,
            kf,
            pms_ams: ((pms & 7) << 4) | (base.ams & 3),
            pms2_ams2: ((pms2 & 7) << 4) | (base.ams2 & 3),
            lfo_freq: base.lfo_freq,
            amd: base.amd,
            pmd,
            lfo2_freq: base.lfo2_freq,
            amd2: base.amd2,
            pmd2,
            wave_sync: (if base.lfo2_sync { 0x20 } else { 0 })
                | (if base.lfo_sync { 0x10 } else { 0 })
                | ((base.lfo2_wave & 3) << 2)
                | (base.lfo_wave & 3),
            dt1_mul,
            wf_fine,
            tl,
            ks_fix_ar,
            ame_d1r,
            dt2_d2r,
            egs_rev,
            d1l_rr,
        };

        if self.regs != next {
            self.regs = next;
            self.dirty = true;
        }
    }

    #[inline]
    fn push_sample(&mut self, sample: i32) {
        if sample == 0 && !self.active && !self.key_held {
            self.silent_pushed = self.silent_pushed.saturating_add(1);
        } else {
            self.silent_pushed = 0;
        }
        let idx = usize::from(self.write_pos) & (TAPS - 1);
        self.ring[idx] = sample as f32 * (1.0 / 32768.0);
        self.write_pos = (self.write_pos.wrapping_add(1)) & ((TAPS as u8) - 1);
    }

    /// Steps one host-rate sample of the TX81Z (`YM2414` OPZ + `YM3012`) voice.
    pub fn step(
        &mut self,
        hz: f32,
        host_sr: f32,
        gate: bool,
        trigger: Option<f32>,
        raw_lock: &SoundLock,
        resolved_lock: &SoundLock,
        _calibrated: bool,
    ) -> f32 {
        let host = if host_sr.is_finite() {
            host_sr.clamp(8_000.0_f32, 384_000.0_f32)
        } else {
            48_000.0_f32
        };

        let safe_hz = if hz.is_finite() {
            hz.clamp(16.0_f32, 16_000.0_f32)
        } else {
            110.0_f32
        };

        let valid_trigger=trigger.filter(|v|v.is_finite()&&*v>0.0);
        let gate=gate && !(trigger.is_some()&&valid_trigger.is_none());
        if valid_trigger.is_some() {
            // Sync the new patch before checking its LFO sync flags.
            self.sync_from_lock(safe_hz,resolved_lock,raw_lock,valid_trigger);
            // Re-articulate cleanly on retrigger while gate remained high
            let mut i = 0usize;
            while i < 4 {
                self.ops[i].keyonoff(0, KEYON_NORMAL);
                self.ops[i].clock_keystate(0);
                self.ops[i].keyonoff(1, KEYON_NORMAL);
                i += 1;
            }
            if self.regs.lfo_sync() {
                self.lfo_counter[0] = 0;
            }
            if self.regs.lfo2_sync() {
                self.lfo_counter[1] = 0;
            }
            self.key_held = true;
            self.active = true;
            self.dirty = true;
            self.silent_pushed = 0;
        } else if !gate && self.key_held {
            let on = 0;
            let mut i = 0usize;
            while i < 4 {
                self.ops[i].keyonoff(on, KEYON_NORMAL);
                i += 1;
            }
            self.key_held = false;
            self.dirty = true;
        }

        if self.is_idle() {
            return 0.0_f32;
        }

        self.sync_from_lock(safe_hz, resolved_lock, raw_lock, valid_trigger);

        if !self.primed {
            self.primed = true;
            self.phase_q32 = 0;
        }

        let ratio = (OPZ_SAMPLE_RATE_HZ as f64) / (host as f64);
        let step_q32 = (ratio * 4_294_967_296.0_f64).max(1.0_f64) as u64;

        let kernel = output_kernel(OPZ_SAMPLE_RATE_HZ, host);
        let frac = (self.phase_q32 & 0xffff_ffff) as f32 * (1.0_f32 / 4_294_967_296.0_f32);
        let scaled = frac * (PHASES as f32);
        let p_idx = (scaled as usize).min(PHASES - 1);
        let alpha = scaled - (p_idx as f32);
        let row0 = &kernel[p_idx];
        let row1 = &kernel[p_idx + 1];

        let newest = usize::from(self.write_pos.wrapping_sub(1)) & (TAPS - 1);
        let mut acc = 0.0_f32;
        let mut k = 0usize;
        while k < TAPS {
            let tap = row0[k] + alpha * (row1[k] - row0[k]);
            let r_idx = newest.wrapping_sub(k) & (TAPS - 1);
            acc += self.ring[r_idx] * tap;
            k += 1;
        }

        self.phase_q32 = self.phase_q32.wrapping_add(step_q32);
        let whole = (self.phase_q32 >> 32) as usize;
        self.phase_q32 &= 0xffff_ffff;
        let mut n = 0usize;
        while n < whole {
            let s = self.step_native_chip();
            self.push_sample(s);
            n += 1;
        }

        acc
    }
}

#[inline]
const fn alg_ops_mask(alg_bits: u32) -> u32 {
    alg_bits >> 7
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hz_to_opz_kc_kf_returns_zero_for_nonpositive_or_nonfinite_hz() {
        for hz in [0.0_f32, -1.0_f32, -100.0_f32, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(hz_to_opz_kc_kf(hz), (0x00, 0x00), "hz={hz}");
        }
    }

    #[test]
    fn hz_to_opz_kc_kf_saturates_at_high_hz() {
        assert_eq!(hz_to_opz_kc_kf(1.0e30_f32), (0x7e, 0xfc));
    }

    #[test]
    fn hz_to_opz_kc_kf_is_deterministic_and_in_range() {
        for hz in [16.0_f32, 20.0_f32, 55.0_f32, 440.0_f32, 1000.0_f32, 16000.0_f32] {
            let (kc1, kf1) = hz_to_opz_kc_kf(hz);
            let (kc2, kf2) = hz_to_opz_kc_kf(hz);
            assert_eq!((kc1, kf1), (kc2, kf2));
            assert!(kc1 <= 0x7e);
            assert_eq!(kf1 & 0x03, 0, "key fraction must be 4-bit shifted");
        }
    }

    #[test]
    fn opz_key_code_to_phase_step_is_deterministic_and_positive() {
        for code in (0..8192_u32).step_by(997) {
            for delta in [-2000_i32, 0, 2000] {
                let a = opz_key_code_to_phase_step(code, delta);
                let b = opz_key_code_to_phase_step(code, delta);
                assert_eq!(a, b);
                assert!(a > 0);
            }
        }
    }

    #[test]
    fn ym2414_core_generate_sample_is_deterministic_across_identical_cores() {
        let mut a = Ym2414Core::new();
        let mut b = Ym2414Core::new();
        for _ in 0..64 {
            assert_eq!(a.generate_sample(), b.generate_sample());
        }
    }

    #[test]
    fn ym2414_core_reset_restores_fresh_core_output() {
        let mut reset_core = Ym2414Core::new();
        let fresh_core = Ym2414Core::new();
        let mut fresh_core = fresh_core;
        for _ in 0..32 {
            reset_core.generate_sample();
        }
        reset_core.reset();
        assert_eq!(reset_core.generate_sample(), fresh_core.generate_sample());
    }

    #[test]
    fn tx81z_voice_step_is_finite_and_deterministic() {
        let patch = Tx81zCleanPreset::from_index(0).patch();
        let lock = SoundLock::default();
        let mut a = Tx81zVoice::new();
        let mut b = Tx81zVoice::new();
        a.set_patch(Some(patch));
        b.set_patch(Some(patch));
        for n in 0..128 {
            let hz = if n % 2 == 0 { 55.0_f32 } else { 440.0_f32 };
            let gate = n < 96;
            let sa = a.step(hz, 48_000.0, gate, None, &lock, &lock, false);
            let sb = b.step(hz, 48_000.0, gate, None, &lock, &lock, false);
            assert!(sa.is_finite());
            assert!(sb.is_finite());
            assert_eq!(sa, sb);
        }
    }

    #[test]
    fn tx81z_voice_step_handles_nonfinite_and_extreme_hz() {
        let patch = Tx81zCleanPreset::from_index(3).patch();
        let lock = SoundLock::default();
        let mut voice = Tx81zVoice::new();
        voice.set_patch(Some(patch));
        for hz in [f32::NAN, f32::INFINITY, -1000.0_f32, 0.0_f32, 1.0e9_f32] {
            let s = voice.step(hz, 48_000.0, true, None, &lock, &lock, false);
            assert!(s.is_finite(), "hz={hz}");
        }
    }

    #[test]
    fn tx81z_voice_step_handles_bad_host_sr_and_trigger() {
        let patch = Tx81zCleanPreset::from_index(7).patch();
        let lock = SoundLock::default();
        let mut voice = Tx81zVoice::new();
        voice.set_patch(Some(patch));
        let s1 = voice.step(440.0, f32::NAN, true, Some(f32::NAN), &lock, &lock, false);
        let s2 = voice.step(440.0, 1.0_f32, true, Some(0.0_f32), &lock, &lock, false);
        let s3 = voice.step(440.0, 192_000.0, true, Some(f32::INFINITY), &lock, &lock, false);
        assert!(s1.is_finite() && s2.is_finite() && s3.is_finite());
    }

    #[test]
    fn fixed_frequency_units_and_reference_mode_are_distinct(){
        for freq in [8,192,1536,32640] {
            let mut sub=0;let mut sum=0u64;
            for _ in 0..4096{sum+=u64::from(fixed_phase_step(freq,&mut sub,FixedFrequencyScale::NominalHz));}
            let hz=sum as f64/4096.0*OPZ_SAMPLE_RATE_HZ as f64/1048576.0;
            assert!((hz/freq as f64-1.0).abs()<0.0002);
            let mut ref_sub=0;let mut legacy=0u64;
            for _ in 0..4096{legacy+=u64::from(fixed_phase_step(freq,&mut ref_sub,FixedFrequencyScale::PinnedYmfm));}
            assert_eq!(sum,1024*legacy);
        }
    }
    #[test]
    fn phase_table_accepts_extreme_signed_offsets(){
        assert_eq!(opz_key_code_to_phase_step(0,i32::MIN),OPM_PHASE_STEP[0]>>7);
        assert_eq!(opz_key_code_to_phase_step(0x1fff,i32::MAX),OPM_PHASE_STEP[767]);
        for code in 0..8192 {for delta in [-2000,0,2000]{assert!(opz_key_code_to_phase_step(code,delta)>0);}}
    }
    #[test]
    fn explicit_patch_is_not_revoiced_by_macro_locks_or_calibration(){
        let patch=Tx81zCleanPreset::DarksideReese.patch();
        let mut a=Tx81zVoice::new();let mut b=Tx81zVoice::new();
        a.set_patch(Some(patch));b.set_patch(Some(patch));
        let empty=SoundLock::default();
        let lock=SoundLock{mask:255,values:[1.0;8],..SoundLock::default()};
        for i in 0..2048 {
            let trigger=(i==0).then_some(1.0);
            let x=a.step(110.0,48000.0,true,trigger,&empty,&empty,false);
            let y=b.step(110.0,48000.0,true,trigger,&lock,&lock,true);
            assert_eq!(x,y);
        }
        let mut silent=Tx81zVoice::new();
        for i in 0..128{
            assert_eq!(silent.step(110.0,48000.0,true,(i==0).then_some(0.0),&empty,&empty,false),0.0);
        }
        assert!(silent.is_idle());
    }
    #[test]
    fn native_resampler_does_not_clock_ahead_of_host(){
        let mut core=Ym2414Core::new();
        let mut r=OpzResampler::default();
        let clocks=core.total_clocks;
        assert_eq!(r.next_frame(&mut core,192000.0),[0.0;2]);
        assert_eq!(core.total_clocks,clocks);
        for _ in 0..3 {r.next_frame(&mut core,192000.0);}
        assert_eq!(core.total_clocks,clocks.wrapping_add(1));
    }
    #[test]
    fn compact_channel_noise_and_dual_random_lfo_match_native_channel_seven(){
        let mut patch=Tx81zCleanPreset::DarksideReese.patch();
        patch.noise_enable=true;patch.noise_freq=19;
        patch.lfo_wave=3;patch.lfo2_wave=3;
        patch.pms=4;patch.pms2=3;patch.ams=2;patch.ams2=2;
        patch.amd=50;patch.amd2=33;patch.lfo_freq=0xd4;patch.lfo2_freq=0xbe;
        patch.ops[0].fix_mode=true;patch.ops[0].fix_range=0;patch.ops[0].fix_freq=12;
        for op in &mut patch.ops{op.am_enable=true;op.ar=31;op.d2r=0;}
        let mut core=Ym2414Core::new();
        core.load_channel_patch(7,&patch);
        let (kc,kf)=hz_to_opz_kc_kf(110.0);
        core.set_channel_note(7,kc,kf,true);
        let mut voice=Tx81zVoice::new();voice.set_patch(Some(patch));
        let lock=SoundLock::default();
        voice.sync_from_lock(110.0,&lock,&lock,Some(1.0));
        for op in &mut voice.ops{op.keyonoff(1,KEYON_NORMAL);}
        voice.key_held=true;
        for frame in 0..4096 {
            let [l,r]=core.generate_sample();
            assert_eq!(l,r,"full-core mono output at {frame}");
            assert_eq!(voice.step_native_chip(),l,"compact native frame {frame}");
        }
    }

    #[test]
    fn all_eight_opz_waveforms_produce_distinct_harmonic_spectra() {
        let mut energies = [0i64; 8];
        let mut first_samples = [[0i32; 160]; 8];
        for wf in 0..8u8 {
            let mut core = Ym2414Core::new();
            let mut patch = OpzChannelPatch::default();
            patch.alg = 7; // pure carrier view on O4
            patch.fb = 0;
            patch.ops[0].tl = 127;
            patch.ops[1].tl = 127;
            patch.ops[2].tl = 127;
            patch.ops[3] = OpzOperatorPatch::ratio_op(1, 0, 0, 0, wf, 4, 0, 31, 0, 0, 0, 12, 0);
            core.load_channel_patch(0, &patch);
            core.set_channel_note(0, 0x4a, 0x00, true);
            for i in 0..256 {
                let [l, r] = core.generate_sample();
                assert_eq!(l, r);
                if i < 160 {
                    first_samples[wf as usize][i] = l;
                }
                energies[wf as usize] += i64::from(l.abs());
            }
            assert!(energies[wf as usize] > 10_000, "waveform {wf} silent");
        }
        // Every OPZ waveform 0..7 must be pairwise distinct!
        for a in 0..8 {
            for b in (a + 1)..8 {
                assert_ne!(
                    first_samples[a], first_samples[b],
                    "waveforms {a} and {b} produced identical sample traces"
                );
            }
        }
    }

    #[test]
    fn tx81z_voice_drains_polyphase_history_and_renders_all_cleanroom_presets() {
        for idx in 0..8 {
            let mut voice = Tx81zVoice::new();
            voice.set_patch(Some(Tx81zCleanPreset::from_index(idx).patch()));
            let lock = SoundLock::default();
            let mut peak = 0.0_f32;
            for n in 0..2_400 {
                let s = voice.step(
                    55.0,
                    48_000.0,
                    n < 1_200,
                    if n == 0 { Some(0.95) } else { None },
                    &lock,
                    &lock,
                    true,
                );
                assert!(s.is_finite());
                peak = peak.max(s.abs());
            }
            assert!(peak > 0.0125, "preset {idx} too quiet: {peak}");

            for _ in 0..200_000 {
                let _ = voice.step(55.0, 48_000.0, false, None, &lock, &lock, true);
                if voice.is_idle() {
                    break;
                }
            }
            assert!(voice.is_idle(), "preset {idx} failed to drain and idle");
        }
    }
}
