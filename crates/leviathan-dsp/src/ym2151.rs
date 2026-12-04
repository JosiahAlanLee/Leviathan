// The YM2151/YM2164 ("OPM"/"OPP") chip core is adapted from Aaron Giles's ymfm
// library (`src/ymfm.h`, `src/ymfm_fm.h`, `src/ymfm_fm.ipp`, `src/ymfm_opm.h`,
// and `src/ymfm_opm.cpp` at commit 81aec25ccbb98f4873a255f7551ac4dadac59b4a).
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
// Register logic and tables follow pinned ymfm. Differential sample parity
// and bench-measured hardware parity remain unverified.

//! Register-level Yamaha YM2151 ("OPM") / YM2164 ("OPP") 8-channel, 4-operator
//! FM synthesis core, YM3012 floating-point DAC quantizer, polyphase resampler,
//! and Leviathan opt-in `FM4` chip-lane voice driver (`#![no_std]`).

use leviathan_core::SoundLock;

use crate::dac::{decode_ym3012_word, encode_ym3012_word};
use crate::lock_param;
use crate::polyphase::{output_kernel, PHASES, TAPS};

/// Standard NTSC colorburst master clock (`3.579545 MHz`) used in arcade boards,
/// Sharp X1, and Yamaha DX21/DX27/DX100/FB-01 designs.
pub const NTSC_CLOCK_HZ: u32 = 3_579_545;

/// Sharp X68000 / Capcom CPS-1 master clock (`4.000000 MHz`).
pub const X68000_CLOCK_HZ: u32 = 4_000_000;

/// Default input clock prescaler (`2` master clocks per operator slot).
pub const DEFAULT_PRESCALE: u8 = 2;

/// Hardware FM channels per YM2151/YM2164 IC.
pub const CHANNEL_COUNT: usize = 8;

/// Operators per FM channel (`M1/O1`, `C1/O2`, `M2/O3`, `C2/O4`).
pub const OPS_PER_CHANNEL: usize = 4;

/// Total FM operators per YM2151/YM2164 IC (`8 * 4 = 32`).
pub const OPERATOR_COUNT: usize = CHANNEL_COUNT * OPS_PER_CHANNEL;

/// Bitmask covering all 8 hardware channels (`0xFF`).
pub const ALL_CHANNELS: u8 = ((1u16 << CHANNEL_COUNT) - 1) as u8;

/// Master clocks per native output sample at `DEFAULT_PRESCALE` (`32 * 2 = 64`).
pub const CLOCKS_PER_SAMPLE: u32 = (OPERATOR_COUNT as u32) * (DEFAULT_PRESCALE as u32);

/// Native OPM output sample rate at `3.579545 MHz` (`55_930.390625 Hz`).
pub const OPM_SAMPLE_RATE_HZ: f32 = (NTSC_CLOCK_HZ as f32) / (CLOCKS_PER_SAMPLE as f32);

/// Status flag bit set when Timer A overflows (`0x01`).
pub const STATUS_TIMERA: u8 = 0x01;

/// Status flag bit set when Timer B overflows (`0x02`).
pub const STATUS_TIMERB: u8 = 0x02;

/// Status flag bit returned while the write busy period is active (`0x80`).
pub const STATUS_BUSY: u8 = 0x80;

const REG_MODE: u8 = 0x14;
const EG_CLOCK_DIVIDER: u32 = 3;
const EG_QUIET: u16 = 0x380;
const WAVEFORM_LENGTH: usize = 1024;
const LFO_WAVEFORM_LENGTH: usize = 256;
const PHASE_STEP_DYNAMIC: u32 = 1;

const KEYON_NORMAL: u8 = 0;
const KEYON_CSM: u8 = 2;

// ============================================================================
// Static .rodata lookup tables (zero per-instance stack footprint)
// ============================================================================

/// Quarter-wave 4.8 fixed-point logarithmic sine attenuation table extracted
/// from Yamaha FM silicon (256 entries).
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

/// Full 1024-entry OPM sine table with sign bit in bit 15 (compile-time `.rodata`).
static WAVEFORM_SIN: [u16; WAVEFORM_LENGTH] = build_sin_waveform();

const fn build_sin_waveform() -> [u16; WAVEFORM_LENGTH] {
    let mut table = [0u16; WAVEFORM_LENGTH];
    let mut index = 0usize;
    while index < WAVEFORM_LENGTH {
        let idx = if (index & 0x100) != 0 { !index } else { index };
        let att = SIN_TABLE[idx & 0xff];
        let sign = ((index >> 9) & 1) as u16;
        table[index] = att | (sign << 15);
        index += 1;
    }
    table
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
    0x00000000, 0x00000000, 0x10101010, 0x10101010, // 0-3
    0x10101010, 0x10101010, 0x11101110, 0x11101110, // 4-7
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 8-11
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 12-15
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 16-19
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 20-23
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 24-27
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 28-31
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 32-35
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 36-39
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 40-43
    0x10101010, 0x10111010, 0x11101110, 0x11111110, // 44-47
    0x11111111, 0x21112111, 0x21212121, 0x22212221, // 48-51
    0x22222222, 0x42224222, 0x42424242, 0x44424442, // 52-55
    0x44444444, 0x84448444, 0x84848484, 0x88848884, // 56-59
    0x88888888, 0x88888888, 0x88888888, 0x88888888, // 60-63
];

/// Fine detune (`DT1`) phase step delta indexed by 5-bit keycode and `DT1 & 3`.
static DETUNE_ADJUSTMENT: [[u8; 4]; 32] = [
    [0, 0, 1, 2],
    [0, 0, 1, 2],
    [0, 0, 1, 2],
    [0, 0, 1, 2],
    [0, 1, 2, 2],
    [0, 1, 2, 3],
    [0, 1, 2, 3],
    [0, 1, 2, 3],
    [0, 1, 2, 4],
    [0, 1, 3, 4],
    [0, 1, 3, 4],
    [0, 1, 3, 5],
    [0, 2, 4, 5],
    [0, 2, 4, 6],
    [0, 2, 4, 6],
    [0, 2, 5, 7],
    [0, 2, 5, 8],
    [0, 3, 6, 8],
    [0, 3, 6, 9],
    [0, 3, 7, 10],
    [0, 4, 8, 11],
    [0, 4, 8, 12],
    [0, 4, 9, 13],
    [0, 5, 10, 14],
    [0, 5, 11, 16],
    [0, 6, 12, 17],
    [0, 6, 13, 19],
    [0, 7, 14, 20],
    [0, 8, 16, 22],
    [0, 8, 16, 22],
    [0, 8, 16, 22],
    [0, 8, 16, 22],
];

/// Coarse inharmonic detune (`DT2`) delta in `1/64` semitones (`0, +600, +781, +950` cents).
static DETUNE2_DELTA: [i32; 4] = [
    0,
    (600 * 64 + 50) / 100,
    (781 * 64 + 50) / 100,
    (950 * 64 + 50) / 100,
];

/// YM2151 base phase-step table from David Viens's analysis, as reproduced
/// by ymfm with permission (`12 * 64 = 768` entries, octave 7).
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
    op2in | (op3in << 1) | (op4in << 4) | (op1out << 7) | (op2out << 8) | (op3out << 9)
}

/// 8 OPM 4-operator routing bitmasks (`O1`, `O2`, `O3`, `O4` in synthesis order).
static ALGORITHM_OPS: [u16; 8] = [
    alg_entry(1, 2, 3, 0, 0, 0), // 0: O1 -> O2 -> O3 -> O4 -> out (O4)
    alg_entry(0, 5, 3, 0, 0, 0), // 1: (O1 + O2) -> O3 -> O4 -> out (O4)
    alg_entry(0, 2, 6, 0, 0, 0), // 2: (O1 + (O2 -> O3)) -> O4 -> out (O4)
    alg_entry(1, 0, 7, 0, 0, 0), // 3: ((O1 -> O2) + O3) -> O4 -> out (O4)
    alg_entry(1, 0, 3, 0, 1, 0), // 4: ((O1 -> O2) + (O3 -> O4)) -> out (O2+O4)
    alg_entry(1, 1, 1, 0, 1, 1), // 5: ((O1 -> O2) + (O1 -> O3) + (O1 -> O4)) -> out (O2+O3+O4)
    alg_entry(1, 0, 0, 0, 1, 1), // 6: ((O1 -> O2) + O3 + O4) -> out (O2+O3+O4)
    alg_entry(0, 0, 0, 1, 1, 1), // 7: (O1 + O2 + O3 + O4) -> out (O1+O2+O3+O4)
];

/// Static LFO waveforms 0..=2 (sawtooth, square, triangle); AM in low 8 bits,
/// signed PM in upper 8 bits (`int16_t` encoding matching `ymfm_opm.cpp`).
static LFO_STATIC_WAVEFORMS: [[i16; LFO_WAVEFORM_LENGTH]; 3] = build_lfo_waveforms();

const fn build_lfo_waveforms() -> [[i16; LFO_WAVEFORM_LENGTH]; 3] {
    let mut tables = [[0i16; LFO_WAVEFORM_LENGTH]; 3];
    let mut index = 0usize;
    while index < LFO_WAVEFORM_LENGTH {
        let idx8 = index as u8;
        // Waveform 0: sawtooth
        let am0 = idx8 ^ 0xff;
        let pm0 = idx8;
        tables[0][index] = ((am0 as u16) | ((pm0 as u16) << 8)) as i16;

        // Waveform 1: square
        let am1 = if (idx8 & 0x80) != 0 { 0u8 } else { 0xffu8 };
        let pm1 = am1 ^ 0x80;
        tables[1][index] = ((am1 as u16) | ((pm1 as u16) << 8)) as i16;

        // Waveform 2: triangle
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

/// Gappy 4-bit OPM note code (`0..=14`, skipping `3, 7, 11, 15`) for each
/// semitone `0..12` within an octave block (`0 = C#`, `8 = A`, `11 = C`).
static SEMITONE_TO_NOTE_CODE: [u8; 12] = [0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14];

// ============================================================================
// Pure-integer helpers & YM3012 floating-point DAC transfer
// ============================================================================

#[inline]
const fn bitfield(value: u32, start: u32, length: u32) -> u32 {
    (value >> start) & ((1u32 << length) - 1)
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

/// Converts a 13-bit OPM `block_freq` (`BBBCCCCFFFFFF`) and signed `1/64`-semitone
/// `delta` into a `10.10` operator phase step (`MUL = 1`).
#[inline]
pub fn opm_key_code_to_phase_step(block_freq: u32, delta: i32) -> u32 {
    // Normalize the absolute code in i64: public callers can supply any
    // i32 delta, whereas the upstream chip path has a bounded delta.
    let block = i64::from(bitfield(block_freq, 10, 3));
    let adjusted = bitfield(block_freq, 6, 4) - bitfield(block_freq, 8, 2);
    let within = i64::from((adjusted << 6) | bitfield(block_freq, 0, 6));
    let absolute = (block * 768 + within + i64::from(delta)).clamp(0, 8 * 768 - 1);
    let octave = (absolute / 768) as u32;
    OPM_PHASE_STEP[(absolute % 768) as usize] >> (7 - octave)
}

/// Simulates the serial floating-point truncation of the companion Yamaha YM3012
/// DAC (`10`-bit mantissa + `3`-bit exponent, `16`-bit dynamic range).
///
/// Matches both `ymfm::roundtrip_fp` and `crate::dac::{encode_ym3012_word, decode_ym3012_word}`
/// across all `i16` inputs.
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

/// Converts a target fundamental frequency in Hz (at nominal `55,930.39 Hz` OPM
/// sample rate) into `(kc, kf_reg)` (`0x28` Key Code and `0x30` Key Fraction `<< 2`)
/// via binary search over the silicon `OPM_PHASE_STEP` table.
#[inline]
pub fn hz_to_opm_kc_kf(hz: f32) -> (u8, u8) {
    if !hz.is_finite() || hz <= 0.0_f32 {
        return (0x00, 0x00);
    }
    // Phase accumulator is 20 bits (1_048_576 per cycle) at OPM_SAMPLE_RATE_HZ.
    let target_f = hz * ((1u32 << 20) as f32 / OPM_SAMPLE_RATE_HZ);
    let min_step = OPM_PHASE_STEP[0] >> 7; // 324 (~17.28 Hz)
    if target_f <= min_step as f32 {
        return (0x00, 0x00);
    }
    if target_f >= OPM_PHASE_STEP[767] as f32 {
        return (0x7e, 0xfc);
    }
    let target = (target_f + 0.5_f32) as u32;

    // Select octave block 0..=7 so `(target << (7 - block))` lands inside [41568, 82976].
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
        let prev_err = (OPM_PHASE_STEP[lo - 1] >> shift).abs_diff(target);
        let curr_err = (OPM_PHASE_STEP[lo] >> shift).abs_diff(target);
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
// Chip Variant, Envelope State, and Host Bus Callbacks
// ============================================================================

/// Hardware IC variant within the Yamaha OPM family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpmVariant {
    /// Yamaha YM2151 ("OPM"): arcade boards, Sharp X1/X68000, DX21/DX27/DX100.
    Ym2151,
    /// Yamaha YM2164 ("OPP"): FB-01, IBM Music Feature Card, Korg DS-8/707.
    /// Identical FM synthesis path with half-frequency (`2x` period) Timer B.
    Ym2164,
}

impl Default for OpmVariant {
    fn default() -> Self {
        Self::Ym2151
    }
}

/// Hardware envelope generator state for an OPM operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EnvelopeState {
    Attack = 1,
    Decay = 2,
    Sustain = 3,
    Release = 4,
}

/// Host bus interface for external timer scheduling, write-busy timing, IRQ line
/// transitions, and the 2-bit `CT1`/`CT2` general-purpose output port (`0x1B`).
pub trait OpmCallbacks {
    /// Schedules or cancels (`duration_in_clocks < 0`) Timer A (`0`) or Timer B (`1`)
    /// measured in input master clocks (`period * 32 * prescale`).
    fn set_timer(&mut self, _timer: usize, _duration_in_clocks: i32) {}

    /// Marks the chip busy for `clocks` input master clocks (`32 * prescale` = `64`).
    fn set_busy_end(&mut self, _clocks: u32) {}

    /// Queries whether an externally tracked busy window is still active.
    fn is_busy(&self) -> bool {
        false
    }

    /// Notifies the host when the active-high IRQ state transitions.
    fn update_irq(&mut self, _asserted: bool) {}

    /// Receives writes to the 2-bit `CT` output port (`data = reg_1b >> 6`, bits `1:0`).
    fn write_io(&mut self, _port: u8, _data: u8) {}
}

/// Zero-sized no-op callback implementation for standalone synthesis.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopOpmCallbacks;

impl OpmCallbacks for NoopOpmCallbacks {}

// ============================================================================
// OPM Operator, Channel, and Register File
// ============================================================================

#[derive(Clone, Copy, Debug)]
struct OpDataCache {
    phase_step: u32,
    total_level: u16,
    block_freq: u16,
    eg_sustain: u16,
    detune: i8,
    multiple: u8,
    eg_rate: [u8; 4], // indexed by (EnvelopeState as usize - 1)
}

impl Default for OpDataCache {
    fn default() -> Self {
        Self {
            phase_step: 0,
            total_level: 0x3f8,
            block_freq: 0,
            eg_sustain: 0,
            detune: 0,
            multiple: 1,
            eg_rate: [0; 4],
        }
    }
}

impl OpDataCache {
    #[inline]
    fn rate(&self, state: EnvelopeState) -> u32 {
        u32::from(self.eg_rate[(state as usize) - 1])
    }
}

#[derive(Clone, Copy, Debug)]
struct OpmOperator {
    phase: u32,
    env_attenuation: u16,
    env_state: EnvelopeState,
    key_state: u8,
    keyon_live: u8,
    choffs: u8,
    opoffs: u8,
    cache: OpDataCache,
}

impl OpmOperator {
    const fn new(choffs: u8, opoffs: u8) -> Self {
        Self {
            phase: 0,
            env_attenuation: 0x3ff,
            env_state: EnvelopeState::Release,
            key_state: 0,
            keyon_live: 0,
            choffs,
            opoffs,
            cache: OpDataCache {
                phase_step: 0,
                total_level: 0x3f8,
                block_freq: 0,
                eg_sustain: 0,
                detune: 0,
                multiple: 1,
                eg_rate: [0; 4],
            },
        }
    }

    #[inline]
    fn reset(&mut self) {
        self.phase = 0;
        self.env_attenuation = 0x3ff;
        self.env_state = EnvelopeState::Release;
        self.key_state = 0;
        self.keyon_live = 0;
    }

    #[inline]
    fn keyonoff(&mut self, on: u32, kind: u8) {
        self.keyon_live = (self.keyon_live & !(1u8 << kind)) | (((on & 1) as u8) << kind);
    }

    #[inline]
    fn prepare(&mut self, regs: &OpmRegisters) -> bool {
        regs.cache_operator_data(usize::from(self.choffs), usize::from(self.opoffs), &mut self.cache);
        self.clock_keystate(u8::from(self.keyon_live != 0));
        self.keyon_live &= !(1u8 << KEYON_CSM);
        self.env_state != EnvelopeState::Release || self.env_attenuation < EG_QUIET
    }

    #[inline]
    fn start_attack(&mut self) {
        if self.env_state == EnvelopeState::Attack {
            return;
        }
        self.env_state = EnvelopeState::Attack;
        self.phase = 0;
        if self.cache.rate(EnvelopeState::Attack) >= 62 {
            self.env_attenuation = 0;
        }
    }

    #[inline]
    fn start_release(&mut self) {
        if self.env_state == EnvelopeState::Release {
            return;
        }
        self.env_state = EnvelopeState::Release;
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
    fn clock(&mut self, regs: &OpmRegisters, env_counter: u32, lfo_raw_pm: i32) {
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
        if self.env_state == EnvelopeState::Attack && self.env_attenuation == 0 {
            self.env_state = EnvelopeState::Decay;
        }
        if self.env_state == EnvelopeState::Decay && self.env_attenuation >= self.cache.eg_sustain {
            self.env_state = EnvelopeState::Sustain;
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

        if self.env_state == EnvelopeState::Attack {
            if rate < 62 {
                let delta = ((!u32::from(self.env_attenuation)).wrapping_mul(increment) >> 4) as u16;
                self.env_attenuation = self.env_attenuation.wrapping_add(delta);
            }
        } else {
            let next = self.env_attenuation.wrapping_add(increment as u16);
            self.env_attenuation = if next >= 0x400 { 0x3ff } else { next };
        }
    }

    #[inline]
    fn envelope_attenuation(&self, regs: &OpmRegisters, am_offset: u32) -> u32 {
        let mut result = u32::from(self.env_attenuation);
        if regs.op_lfo_am_enable(usize::from(self.opoffs)) != 0 {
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
    fn compute_volume(&self, regs: &OpmRegisters, phase: u32, am_offset: u32) -> i32 {
        if self.env_attenuation > EG_QUIET {
            return 0;
        }
        let sin_attenuation = u32::from(WAVEFORM_SIN[(phase as usize) & (WAVEFORM_LENGTH - 1)]);
        let env_attenuation = self.envelope_attenuation(regs, am_offset) << 2;
        let result = attenuation_to_volume((sin_attenuation & 0x7fff) + env_attenuation) as i32;
        if (sin_attenuation & 0x8000) != 0 {
            -result
        } else {
            result
        }
    }

    #[inline]
    fn compute_noise_volume(&self, regs: &OpmRegisters, am_offset: u32) -> i32 {
        let result = ((self.envelope_attenuation(regs, am_offset) ^ 0x3ff) << 1) as i32;
        if (regs.noise_state & 1) != 0 {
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
struct OpmChannel {
    feedback: [i16; 2],
    feedback_in: i16,
}

impl OpmChannel {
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
        // Hardware slot mapping: [M1 (ch+0), C1 (ch+16), M2 (ch+8), C2 (ch+24)].
        [ch, ch + 16, ch + 8, ch + 24]
    }
}

#[derive(Clone, Debug)]
struct OpmRegisters {
    lfo_counter: u32,
    noise_lfsr: u32,
    noise_counter: u8,
    noise_state: u8,
    lfo_am: u8,
    regdata: [u8; 256],
    lfo_noise_table: [u8; LFO_WAVEFORM_LENGTH],
}

impl OpmRegisters {
    const fn new() -> Self {
        let mut regdata = [0u8; 256];
        let mut ch = 0x20usize;
        while ch < 0x28 {
            regdata[ch] = 0xc0;
            ch += 1;
        }
        Self {
            lfo_counter: 0,
            noise_lfsr: 1,
            noise_counter: 0,
            noise_state: 0,
            lfo_am: 0,
            regdata,
            lfo_noise_table: [0u8; LFO_WAVEFORM_LENGTH],
        }
    }

    fn reset(&mut self) {
        // Matches ymfm `opm_registers::reset()`: clears `m_regdata` and re-enables
        // L+R panning (`0xC0`) while preserving running LFO/LFSR counters across IC reset.
        self.regdata = [0u8; 256];
        let mut ch = 0x20usize;
        while ch < 0x28 {
            self.regdata[ch] = 0xc0;
            ch += 1;
        }
    }

    #[inline]
    fn byte(&self, offset: usize, start: u32, count: u32) -> u32 {
        bitfield(u32::from(self.regdata[offset & 0xff]), start, count)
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
    ) -> u32 {
        (self.byte(offset1, start1, count1) << count2) | self.byte(offset2, start2, count2)
    }

    #[inline]
    fn lfo_reset(&self) -> u32 {
        self.byte(0x01, 1, 1)
    }
    #[inline]
    fn noise_frequency(&self) -> u8 {
        (self.byte(0x0f, 0, 5) as u8) ^ 0x1f
    }
    #[inline]
    fn noise_enable(&self) -> u32 {
        self.byte(0x0f, 7, 1)
    }
    #[inline]
    fn timer_a_value(&self) -> u32 {
        self.word(0x10, 0, 8, 0x11, 0, 2)
    }
    #[inline]
    fn timer_b_value(&self) -> u32 {
        self.byte(0x12, 0, 8)
    }
    #[inline]
    fn csm(&self) -> u32 {
        self.byte(0x14, 7, 1)
    }
    #[inline]
    fn reset_timer_b(&self) -> u32 {
        self.byte(0x14, 5, 1)
    }
    #[inline]
    fn reset_timer_a(&self) -> u32 {
        self.byte(0x14, 4, 1)
    }
    #[inline]
    fn enable_timer_b(&self) -> u32 {
        self.byte(0x14, 3, 1)
    }
    #[inline]
    fn enable_timer_a(&self) -> u32 {
        self.byte(0x14, 2, 1)
    }
    #[inline]
    fn load_timer_b(&self) -> u32 {
        self.byte(0x14, 1, 1)
    }
    #[inline]
    fn load_timer_a(&self) -> u32 {
        self.byte(0x14, 0, 1)
    }
    #[inline]
    fn lfo_rate(&self) -> u32 {
        self.byte(0x18, 0, 8)
    }
    #[inline]
    fn lfo_am_depth(&self) -> u32 {
        self.byte(0x19, 0, 7)
    }
    #[inline]
    fn lfo_pm_depth(&self) -> u32 {
        self.byte(0x1a, 0, 7)
    }
    #[inline]
    fn output_bits(&self) -> u8 {
        self.byte(0x1b, 6, 2) as u8
    }
    #[inline]
    fn lfo_waveform(&self) -> usize {
        self.byte(0x1b, 0, 2) as usize
    }

    #[inline]
    fn ch_output_any(&self, ch: usize) -> u32 {
        self.byte(0x20 + ch, 6, 2)
    }
    #[inline]
    fn ch_output_0(&self, ch: usize) -> u32 {
        self.byte(0x20 + ch, 6, 1)
    }
    #[inline]
    fn ch_output_1(&self, ch: usize) -> u32 {
        self.byte(0x20 + ch, 7, 1)
    }
    #[inline]
    fn ch_feedback(&self, ch: usize) -> u32 {
        self.byte(0x20 + ch, 3, 3)
    }
    #[inline]
    fn ch_algorithm(&self, ch: usize) -> usize {
        self.byte(0x20 + ch, 0, 3) as usize
    }
    #[inline]
    fn ch_block_freq(&self, ch: usize) -> u32 {
        self.word(0x28 + ch, 0, 7, 0x30 + ch, 2, 6)
    }
    #[inline]
    fn ch_lfo_pm_sens(&self, ch: usize) -> u32 {
        self.byte(0x38 + ch, 4, 3)
    }
    #[inline]
    fn ch_lfo_am_sens(&self, ch: usize) -> u32 {
        self.byte(0x38 + ch, 0, 2)
    }

    #[inline]
    fn op_detune(&self, op: usize) -> u32 {
        self.byte(0x40 + op, 4, 3)
    }
    #[inline]
    fn op_multiple(&self, op: usize) -> u32 {
        self.byte(0x40 + op, 0, 4)
    }
    #[inline]
    fn op_total_level(&self, op: usize) -> u32 {
        self.byte(0x60 + op, 0, 7)
    }
    #[inline]
    fn op_ksr(&self, op: usize) -> u32 {
        self.byte(0x80 + op, 6, 2)
    }
    #[inline]
    fn op_attack_rate(&self, op: usize) -> u32 {
        self.byte(0x80 + op, 0, 5)
    }
    #[inline]
    fn op_lfo_am_enable(&self, op: usize) -> u32 {
        self.byte(0xa0 + op, 7, 1)
    }
    #[inline]
    fn op_decay_rate(&self, op: usize) -> u32 {
        self.byte(0xa0 + op, 0, 5)
    }
    #[inline]
    fn op_detune2(&self, op: usize) -> usize {
        self.byte(0xc0 + op, 6, 2) as usize
    }
    #[inline]
    fn op_sustain_rate(&self, op: usize) -> u32 {
        self.byte(0xc0 + op, 0, 5)
    }
    #[inline]
    fn op_sustain_level(&self, op: usize) -> u32 {
        self.byte(0xe0 + op, 4, 4)
    }
    #[inline]
    fn op_release_rate(&self, op: usize) -> u32 {
        self.byte(0xe0 + op, 0, 4)
    }

    #[inline]
    fn write(&mut self, index: u8, data: u8) -> Option<(usize, u32)> {
        if index == 0x19 {
            let dest = usize::from(index) + usize::from(data >> 7);
            self.regdata[dest] = data;
        } else if index != 0x1a {
            self.regdata[usize::from(index)] = data;
        }

        if index == 0x08 {
            let ch = usize::from(data & 0x07);
            let opmask = u32::from((data >> 3) & 0x0f);
            Some((ch, opmask))
        } else {
            None
        }
    }

    #[inline]
    fn clock_noise_and_lfo(&mut self) -> i32 {
        let freq = self.noise_frequency();
        let mut rep = 0;
        while rep < 2 {
            self.noise_lfsr <<= 1;
            let bit17 = (self.noise_lfsr >> 17) & 1;
            let bit14 = (self.noise_lfsr >> 14) & 1;
            self.noise_lfsr |= bit17 ^ bit14 ^ 1;

            let count = self.noise_counter;
            self.noise_counter = count.wrapping_add(1);
            if count >= freq {
                self.noise_counter = 0;
                self.noise_state = ((self.noise_lfsr >> 17) & 1) as u8;
            }
            rep += 1;
        }

        let rate = self.lfo_rate();
        let step = (0x10u32 | (rate & 0x0f)) << ((rate >> 4) & 0x0f);
        self.lfo_counter = self.lfo_counter.wrapping_add(step);

        if self.lfo_reset() != 0 {
            self.lfo_counter = 0;
        }

        let lfo = ((self.lfo_counter >> 22) & 0xff) as usize;
        let lfo_noise = ((self.noise_lfsr >> 17) & 0xff) as u8;
        self.lfo_noise_table[(lfo + 1) & 0xff] = lfo_noise;

        let wave = self.lfo_waveform();
        let ampm: i32 = if wave < 3 {
            i32::from(LFO_STATIC_WAVEFORMS[wave][lfo])
        } else {
            let n = u16::from(self.lfo_noise_table[lfo]);
            i32::from((n | (n << 8)) as i16)
        };

        self.lfo_am = ((((ampm as u32) & 0xff) * self.lfo_am_depth()) >> 7) as u8;
        ((ampm >> 8) * (self.lfo_pm_depth() as i32)) >> 7
    }

    #[inline]
    fn lfo_am_offset(&self, ch: usize) -> u32 {
        let sens = self.ch_lfo_am_sens(ch);
        if sens == 0 {
            0
        } else {
            u32::from(self.lfo_am) << (sens - 1)
        }
    }

    #[inline]
    fn cache_operator_data(&self, ch: usize, op: usize, cache: &mut OpDataCache) {
        let block_freq = self.ch_block_freq(ch);
        cache.block_freq = block_freq as u16;
        let keycode = bitfield(block_freq, 8, 5);
        cache.detune = detune_adjustment(self.op_detune(op), keycode) as i8;

        let mul = self.op_multiple(op) * 2;
        cache.multiple = if mul == 0 { 1 } else { mul as u8 };

        if self.lfo_pm_depth() == 0 || self.ch_lfo_pm_sens(ch) == 0 {
            cache.phase_step = self.compute_phase_step(ch, op, cache, 0);
        } else {
            cache.phase_step = PHASE_STEP_DYNAMIC;
        }

        cache.total_level = (self.op_total_level(op) << 3) as u16;

        let mut sl = self.op_sustain_level(op);
        sl |= (sl + 1) & 0x10;
        cache.eg_sustain = (sl << 5) as u16;

        let ksrval = keycode >> (self.op_ksr(op) ^ 3);
        cache.eg_rate[0] = effective_rate(self.op_attack_rate(op) * 2, ksrval);
        cache.eg_rate[1] = effective_rate(self.op_decay_rate(op) * 2, ksrval);
        cache.eg_rate[2] = effective_rate(self.op_sustain_rate(op) * 2, ksrval);
        cache.eg_rate[3] = effective_rate(self.op_release_rate(op) * 4 + 2, ksrval);
    }

    #[inline]
    fn compute_phase_step(&self, ch: usize, op: usize, cache: &OpDataCache, lfo_raw_pm: i32) -> u32 {
        let mut delta = DETUNE2_DELTA[self.op_detune2(op)];
        let pm_sens = self.ch_lfo_pm_sens(ch);
        if pm_sens != 0 {
            if pm_sens < 6 {
                delta = delta.wrapping_add(lfo_raw_pm >> (6 - pm_sens));
            } else {
                delta = delta.wrapping_add(((lfo_raw_pm as u32) << (pm_sens - 5)) as i32);
            }
        }
        let mut phase_step = opm_key_code_to_phase_step(u32::from(cache.block_freq), delta);
        phase_step = phase_step.wrapping_add(i32::from(cache.detune) as u32);
        (phase_step.wrapping_mul(u32::from(cache.multiple))) >> 1
    }
}

// ============================================================================
// Register-level YM2151 (OPM) / YM2164 (OPP) Synthesis IC
// ============================================================================

/// Complete 8-channel, 32-operator Yamaha YM2151 (OPM) / YM2164 (OPP) core.
///
/// Stack footprint is ~`1.5 KiB` (`#![no_std]`, zero heap allocations), keeping
/// all sine, exponential power, ADSR increment, detune, LFO, and silicon phase
/// step tables in shared `.rodata`.
#[derive(Clone, Debug)]
pub struct Ym2151Core {
    regs: OpmRegisters,
    channels: [OpmChannel; CHANNEL_COUNT],
    operators: [OpmOperator; OPERATOR_COUNT],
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
    variant: OpmVariant,
    ym3012_enabled: bool,
}

const _: () = assert!(core::mem::size_of::<Ym2151Core>() <= 2_048);

impl Default for Ym2151Core {
    fn default() -> Self {
        Self::new()
    }
}

impl Ym2151Core {
    /// Creates a reset YM2151 core with `YM3012` output quantization enabled.
    pub fn new() -> Self {
        Self::with_variant(OpmVariant::Ym2151)
    }

    /// Creates a reset OPM/OPP core configured for the requested `OpmVariant`.
    pub fn with_variant(variant: OpmVariant) -> Self {
        let channels = [OpmChannel::new(); CHANNEL_COUNT];

        let mut operators = [OpmOperator::new(0, 0); OPERATOR_COUNT];
        let mut op = 0usize;
        while op < OPERATOR_COUNT {
            operators[op] = OpmOperator::new((op & 7) as u8, op as u8);
            op += 1;
        }

        let mut core = Self {
            regs: OpmRegisters::new(),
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
            variant,
            ym3012_enabled: true,
        };
        core.reset();
        core
    }

    /// Resets registers, operators, channels, timers, and status flags.
    pub fn reset(&mut self) {
        let mut cb = NoopOpmCallbacks;
        self.reset_with_callbacks(&mut cb);
    }

    /// Resets the IC and notifies `callbacks` of timer cancellation and IRQ clear.
    pub fn reset_with_callbacks<C: OpmCallbacks>(&mut self, callbacks: &mut C) {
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

    /// Returns the configured hardware variant (`Ym2151` or `Ym2164`).
    #[inline]
    pub fn variant(&self) -> OpmVariant {
        self.variant
    }

    /// Switches between `Ym2151` (OPM) and `Ym2164` (OPP).
    #[inline]
    pub fn set_variant(&mut self, variant: OpmVariant) {
        self.variant = variant;
    }

    /// Returns whether on-bus `YM3012` 10-bit mantissa / 3-bit exponent DAC
    /// quantization is applied during sample generation (default: `true`).
    #[inline]
    pub fn ym3012_enabled(&self) -> bool {
        self.ym3012_enabled
    }

    /// Enables or bypasses `YM3012` floating-point DAC quantization.
    #[inline]
    pub fn set_ym3012_enabled(&mut self, enabled: bool) {
        self.ym3012_enabled = enabled;
    }

    /// Returns the input clock prescaler (`2` by default).
    #[inline]
    pub fn clock_prescale(&self) -> u8 {
        self.clock_prescale
    }

    /// Sets the input clock prescaler (clamped to `>= 1`).
    #[inline]
    pub fn set_clock_prescale(&mut self, prescale: u8) {
        self.clock_prescale = prescale.max(1);
    }

    /// Computes the integer output sample rate for `input_clock` (`clock / (32 * prescale)`).
    #[inline]
    pub fn sample_rate(&self, input_clock: u32) -> u32 {
        input_clock / ((OPERATOR_COUNT as u32) * u32::from(self.clock_prescale.max(1)))
    }

    /// Forces all 8 channels to refresh cached operator rates and phase steps on
    /// the next sample tick.
    #[inline]
    pub fn invalidate_caches(&mut self) {
        self.modified_channels = ALL_CHANNELS;
    }

    /// Returns the current IRQ line assertion state.
    #[inline]
    pub fn irq_asserted(&self) -> bool {
        self.irq_state
    }

    /// Returns the 2-bit `CT1`/`CT2` general-purpose output lines (`0x1B >> 6`).
    #[inline]
    pub fn ct_outputs(&self) -> u8 {
        self.regs.output_bits()
    }

    /// Reads back the shadow register value at `reg` (`0x00..=0xFF`).
    #[inline]
    pub fn register(&self, reg: u8) -> u8 {
        self.regs.regdata[usize::from(reg)]
    }

    /// Reads the status register (`STATUS_TIMERA | STATUS_TIMERB | STATUS_BUSY`).
    #[inline]
    pub fn read_status(&self) -> u8 {
        let mut status = self.status & !STATUS_BUSY;
        if self.busy_clocks_left > 0 {
            status |= STATUS_BUSY;
        }
        status
    }

    /// Reads the status register consulting `callbacks.is_busy()`.
    #[inline]
    pub fn read_status_with<C: OpmCallbacks>(&self, callbacks: &C) -> u8 {
        let mut status = self.status & !STATUS_BUSY;
        if callbacks.is_busy() {
            status |= STATUS_BUSY;
        }
        status
    }

    /// Bus read handler (`offset & 1 == 1` returns status; `offset & 1 == 0` returns `0xFF`).
    #[inline]
    pub fn read(&self, offset: u32) -> u8 {
        if (offset & 1) == 0 {
            0xff
        } else {
            self.read_status()
        }
    }

    /// Latches the target register address (`A0 = 0`).
    #[inline]
    pub fn write_address(&mut self, data: u8) {
        self.address = data;
    }

    /// Writes `data` to the latched register address (`A0 = 1`).
    #[inline]
    pub fn write_data(&mut self, data: u8) {
        let mut cb = NoopOpmCallbacks;
        self.write_data_with(data, &mut cb);
    }

    /// Writes `data` to the latched register address, notifying `callbacks`.
    #[inline]
    pub fn write_data_with<C: OpmCallbacks>(&mut self, data: u8, callbacks: &mut C) {
        let addr = self.address;
        self.engine_write(addr, data, callbacks);
        if addr == 0x1b {
            callbacks.write_io(0, data >> 6);
        }
        let busy = 32 * u32::from(self.clock_prescale);
        self.busy_clocks_left = busy;
        callbacks.set_busy_end(busy);
    }

    /// Bus write handler (`offset & 1 == 0` -> address port, `1` -> data port).
    #[inline]
    pub fn write(&mut self, offset: u32, data: u8) {
        let mut cb = NoopOpmCallbacks;
        self.write_with(offset, data, &mut cb);
    }

    /// Bus write handler with host callbacks.
    #[inline]
    pub fn write_with<C: OpmCallbacks>(&mut self, offset: u32, data: u8, callbacks: &mut C) {
        if (offset & 1) == 0 {
            self.write_address(data);
        } else {
            self.write_data_with(data, callbacks);
        }
    }

    /// Convenience helper writing `address` followed immediately by `data`.
    #[inline]
    pub fn write_reg(&mut self, reg: u8, data: u8) {
        self.write_address(reg);
        self.write_data(data);
    }

    /// Convenience helper writing `address` + `data` with host callbacks.
    #[inline]
    pub fn write_reg_with<C: OpmCallbacks>(&mut self, reg: u8, data: u8, callbacks: &mut C) {
        self.write_address(reg);
        self.write_data_with(data, callbacks);
    }

    /// Signals expiry of Timer A (`0`) or Timer B (`1`) from an external scheduler.
    #[inline]
    pub fn timer_expired(&mut self, tnum: usize) {
        let mut cb = NoopOpmCallbacks;
        self.timer_expired_with(tnum, &mut cb);
    }

    /// Signals expiry of Timer A (`0`) or Timer B (`1`), updating status, IRQ,
    /// and CSM auto-keyon across all 8 channels.
    pub fn timer_expired_with<C: OpmCallbacks>(&mut self, tnum: usize, callbacks: &mut C) {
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

    /// Advances built-in master-clock counters for busy status and Timers A/B.
    ///
    /// Host integrations that do not maintain an external scheduler can call
    /// `generate_sample_timed()` (which advances `32 * prescale` master clocks
    /// per generated sample automatically) or call `advance_clocks()` directly.
    pub fn advance_clocks(&mut self, master_clocks: u32) {
        let mut cb = NoopOpmCallbacks;
        self.advance_clocks_with(master_clocks, &mut cb);
    }

    /// Advances built-in master-clock counters and notifies `callbacks` on expiry.
    pub fn advance_clocks_with<C: OpmCallbacks>(&mut self, master_clocks: u32, callbacks: &mut C) {
        self.busy_clocks_left = self.busy_clocks_left.saturating_sub(master_clocks);
        // Process events in time order; do not narrow arbitrary u32 clocks
        // to signed i32. Callers should use sample-sized steps on the RT path.
        let mut remaining = master_clocks;
        while remaining != 0 {
            let mut next = remaining;
            for t in 0..2 {
                if self.timer_running[t] && self.timer_clocks_left[t] >= 0 {
                    next = next.min(self.timer_clocks_left[t] as u32);
                }
            }
            for t in 0..2 {
                if self.timer_running[t] && self.timer_clocks_left[t] >= 0 {
                    self.timer_clocks_left[t] -= next as i32;
                }
            }
            remaining -= next;
            for t in 0..2 {
                if self.timer_running[t] && self.timer_clocks_left[t] == 0 {
                    self.timer_expired_with(t, callbacks);
                }
            }
        }
    }

    /// Generates one native stereo `[left, right]` sample (`55,930.39 Hz` at NTSC
    /// clock). Register-level differential parity is a validation target.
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

    /// Generates one native stereo sample and advances built-in Timer A/B & busy
    /// counters by one sample period (`32 * prescale` master clocks).
    #[inline]
    pub fn generate_sample_timed(&mut self) -> [i32; 2] {
        let out = self.generate_sample();
        let sample_clocks = (OPERATOR_COUNT as u32) * u32::from(self.clock_prescale.max(1));
        self.advance_clocks(sample_clocks);
        out
    }

    /// Fills `output` with native-rate stereo `[left, right]` samples.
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
    fn set_reset_status<C: OpmCallbacks>(&mut self, set: u8, reset: u8, callbacks: &mut C) -> u8 {
        self.status = (self.status | set) & !(reset | STATUS_BUSY);
        self.check_interrupts(callbacks);
        self.status
    }

    #[inline]
    fn check_interrupts<C: OpmCallbacks>(&mut self, callbacks: &mut C) {
        let old_state = self.irq_state;
        self.irq_state = (self.status & self.irq_mask) != 0;
        if old_state != self.irq_state {
            callbacks.update_irq(self.irq_state);
        }
    }

    #[inline]
    fn update_timer<C: OpmCallbacks>(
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
                let mult = match self.variant {
                    OpmVariant::Ym2151 => 16i32,
                    OpmVariant::Ym2164 => 32i32,
                };
                mult * ((256 - self.regs.timer_b_value()) as i32)
            };
            let period = (base_period + delta_clocks).max(1);
            let clocks = period * (OPERATOR_COUNT as i32) * i32::from(self.clock_prescale.max(1));
            self.timer_running[tnum] = true;
            self.timer_clocks_left[tnum] = clocks;
            callbacks.set_timer(tnum, clocks);
        } else if !enable {
            self.timer_running[tnum] = false;
            self.timer_clocks_left[tnum] = -1;
            callbacks.set_timer(tnum, -1);
        }
    }

    fn engine_mode_write<C: OpmCallbacks>(&mut self, data: u8, callbacks: &mut C) {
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

        let tb_mask = match self.variant {
            OpmVariant::Ym2151 => 15,
            OpmVariant::Ym2164 => 31,
        };
        let tb_delta = -i32::from(self.total_clocks & tb_mask);
        self.update_timer(1, self.regs.load_timer_b() != 0, tb_delta, callbacks);
        self.update_timer(0, self.regs.load_timer_a() != 0, 0, callbacks);
    }

    fn engine_write<C: OpmCallbacks>(&mut self, regnum: u8, data: u8, callbacks: &mut C) {
        if regnum == REG_MODE {
            self.engine_mode_write(data, callbacks);
            return;
        }
        self.modified_channels = ALL_CHANNELS;
        if let Some((ch, opmask)) = self.regs.write(regnum, data) {
            if ch < CHANNEL_COUNT {
                self.channel_keyonoff(ch, opmask, KEYON_NORMAL);
            }
        }
    }

    #[inline]
    fn channel_keyonoff(&mut self, ch: usize, states: u32, kind: u8) {
        let ops = OpmChannel::op_indices(ch);
        let mut slot = 0usize;
        while slot < 4 {
            self.operators[ops[slot]].keyonoff((states >> slot) & 1, kind);
            slot += 1;
        }
    }

    fn clock_engine(&mut self, chanmask: u8) {
        self.total_clocks = self.total_clocks.wrapping_add(1);

        let prev_prepare = self.prepare_count;
        if self.modified_channels == 0 {
            self.prepare_count = prev_prepare.wrapping_add(1);
        }
        if self.modified_channels != 0 || prev_prepare >= 4096 {
            self.active_channels = 0;
            let mut ch = 0usize;
            while ch < CHANNEL_COUNT {
                if ((chanmask >> ch) & 1) != 0 {
                    let ops = OpmChannel::op_indices(ch);
                    let mut active = false;
                    let mut slot = 0usize;
                    while slot < 4 {
                        if self.operators[ops[slot]].prepare(&self.regs) {
                            active = true;
                        }
                        slot += 1;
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
                let chan = &mut self.channels[ch];
                chan.feedback[0] = chan.feedback[1];
                chan.feedback[1] = chan.feedback_in;
                let ops = OpmChannel::op_indices(ch);
                let mut slot = 0usize;
                while slot < 4 {
                    self.operators[ops[slot]].clock(&self.regs, self.env_counter, lfo_raw_pm);
                    slot += 1;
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
        let ops = OpmChannel::op_indices(ch);
        let am_offset = self.regs.lfo_am_offset(ch);

        let fb = self.regs.ch_feedback(ch);
        let mut opmod: i32 = 0;
        if fb != 0 {
            let sum = i32::from(self.channels[ch].feedback[0])
                + i32::from(self.channels[ch].feedback[1]);
            opmod = sum >> (10 - fb);
        }

        let op0_phase = self.operators[ops[0]].phase_10bit().wrapping_add(opmod as u32);
        let op1value = self.operators[ops[0]].compute_volume(&self.regs, op0_phase, am_offset);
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
        opout[2] = self.operators[ops[1]].compute_volume(&self.regs, op1_phase, am_offset) as i16;
        opout[5] = opout[1].wrapping_add(opout[2]);

        opmod = i32::from(opout[bitfield(algorithm_ops, 1, 3) as usize]) >> 1;
        let op2_phase = self.operators[ops[2]].phase_10bit().wrapping_add(opmod as u32);
        opout[3] = self.operators[ops[2]].compute_volume(&self.regs, op2_phase, am_offset) as i16;
        opout[6] = opout[1].wrapping_add(opout[3]);
        opout[7] = opout[2].wrapping_add(opout[3]);

        let mut result = if self.regs.noise_enable() != 0 && ch == 7 {
            self.operators[ops[3]].compute_noise_volume(&self.regs, am_offset)
        } else {
            opmod = i32::from(opout[bitfield(algorithm_ops, 4, 3) as usize]) >> 1;
            let op3_phase = self.operators[ops[3]].phase_10bit().wrapping_add(opmod as u32);
            self.operators[ops[3]].compute_volume(&self.regs, op3_phase, am_offset)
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
// Stereo Polyphase Resampler for Full 8-Channel Ym2151Core
// ============================================================================

/// Converts native stereo `Ym2151Core` samples (`~55.93 kHz` at NTSC clock or
/// `62.50 kHz` at X68000 clock) to an arbitrary host sample rate using
/// Leviathan's shared 32-tap Blackman-windowed sinc `polyphase::output_kernel`.
#[derive(Clone, Debug)]
pub struct OpmResampler {
    ring_l: [f32; TAPS],
    ring_r: [f32; TAPS],
    write_pos: u8,
    primed: bool,
    phase_q32: u64,
    master_clock_hz: u32,
}

impl Default for OpmResampler {
    fn default() -> Self {
        Self::new(NTSC_CLOCK_HZ)
    }
}

impl OpmResampler {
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

    /// Steps `core` as needed to render one stereo host sample at `host_sr`.
    pub fn next_frame(&mut self, core: &mut Ym2151Core, host_sr: f32) -> [f32; 2] {
        let host = if host_sr.is_finite() {
            host_sr.clamp(8_000.0_f32, 384_000.0_f32)
        } else {
            48_000.0_f32
        };
        let prescale = u32::from(core.clock_prescale().max(1));
        let chip_sr = (self.master_clock_hz.clamp(500_000, 16_000_000) as f32)
            / ((OPERATOR_COUNT as u32 * prescale) as f32);

        if !self.primed {
            // Zero-history causal reconstruction: do not run timers ahead of host time.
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
// Compact Per-Lane OPM Chip Voice for Leviathan `FM4` (`SynthRack`)
// ============================================================================

/// Hardware register parameters for a single OPM operator (`M1/O1`, `C1/O2`, `M2/O3`, `C2/O4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpmOperatorPatch {
    pub dt1: u8,
    pub mul: u8,
    pub tl: u8,
    pub ks: u8,
    pub ar: u8,
    pub am_enable: bool,
    pub d1r: u8,
    pub dt2: u8,
    pub d2r: u8,
    pub d1l: u8,
    pub rr: u8,
}

impl Default for OpmOperatorPatch {
    fn default() -> Self {
        Self {
            dt1: 0,
            mul: 1,
            tl: 0,
            ks: 0,
            ar: 31,
            am_enable: false,
            d1r: 8,
            dt2: 0,
            d2r: 0,
            d1l: 2,
            rr: 10,
        }
    }
}

/// Complete 1-channel OPM hardware patch (usable for `.opm`, DX21/27/100, FB-01,
/// or VGM single-channel register data; file import is not implemented).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpmChannelPatch {
    pub alg: u8,
    pub fb: u8,
    pub pms: u8,
    pub ams: u8,
    pub lfo_freq: u8,
    pub amd: u8,
    pub pmd: u8,
    pub lfo_wave: u8,
    pub noise_enable: bool,
    pub noise_freq: u8,
    /// Operators in synthesis connection order `[O1/M1, O2/C1, O3/M2, O4/C2]`.
    pub ops: [OpmOperatorPatch; 4],
}

impl Default for OpmChannelPatch {
    fn default() -> Self {
        // Original, explicitly register-programmed dual-pair starting patch.
        // Not a factory voice or a match to the old Leviathan macros.
        let mut m1 = OpmOperatorPatch::default();
        m1.tl = 36; m1.mul = 2; m1.d1r = 14; m1.d1l = 6; m1.rr = 8;
        let mut c1 = OpmOperatorPatch::default();
        c1.tl = 6; c1.d1r = 9; c1.d1l = 3; c1.rr = 8;
        let mut m2 = OpmOperatorPatch::default();
        m2.tl = 42; m2.mul = 1; m2.d1r = 12; m2.d1l = 5; m2.rr = 8;
        let mut c2 = OpmOperatorPatch::default();
        c2.tl = 12; c2.d1r = 8; c2.d1l = 2; c2.rr = 8;
        Self {
            alg: 4, fb: 2, pms: 0, ams: 0, lfo_freq: 0, amd: 0, pmd: 0,
            lfo_wave: 0, noise_enable: false, noise_freq: 0,
            ops: [m1, c1, m2, c2],
        }
    }
}


impl OpmChannelPatch {
    /// Validate explicit editor and project data rather than silently masking it.
    pub fn is_valid(&self) -> bool {
        self.alg <= 7 && self.fb <= 7 && self.pms <= 7 && self.ams <= 3
        && self.amd <= 127 && self.pmd <= 127 && self.lfo_wave <= 3 && self.noise_freq <= 31
        && self.ops.iter().all(|op| op.dt1 <= 7 && op.mul <= 15 && op.tl <= 127
            && op.ks <= 3 && op.ar <= 31 && op.d1r <= 31 && op.dt2 <= 3
            && op.d2r <= 31 && op.d1l <= 15 && op.rr <= 15)
    }
}

/// `(MUL, DT2)` pairs matching `fm.rs` `RATIO_TABLE` (`[0.5, 1.0, 1.414, 1.5, 2.0, 2.732, 3.0, 4.0, 5.196, 7.0]`).
static FM4_RATIO_SPECS: [(u8, u8, u8); 10] = [
    // (mul_base, dt2_base, mul_double)
    (0, 0, 1),  // 0.5x  -> O3: 0.5x, O2: 1.0x, O1: 1.0x
    (1, 0, 2),  // 1.0x  -> O3: 1.0x, O2: 2.0x, O1: 1.5x (via MUL=1,DT2=2)
    (1, 1, 2),  // 1.41x -> O3: 1.414x (DT2=1), O2: 2.828x (MUL=2,DT2=1)
    (1, 2, 3),  // 1.5x  -> O3: 1.569x (DT2=2), O2: 3.0x
    (2, 0, 4),  // 2.0x  -> O3: 2.0x, O2: 4.0x, O1: 3.0x
    (2, 1, 4),  // 2.73x -> O3: 2.828x (MUL=2,DT2=1), O2: 5.65x
    (3, 0, 6),  // 3.0x  -> O3: 3.0x, O2: 6.0x, O1: 4.5x
    (4, 0, 8),  // 4.0x  -> O3: 4.0x, O2: 8.0x, O1: 6.0x
    (3, 3, 6),  // 5.20x -> O3: 5.193x (MUL=3,DT2=3), O2: 10.39x
    (7, 0, 12), // 7.0x  -> O3: 7.0x, O2: 12.0x, O1: 10.0x
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ShadowRegs {
    alg_fb: u8,
    kc: u8,
    kf: u8,
    pms_ams: u8,
    lfo_freq: u8,
    amd: u8,
    pmd: u8,
    wave_noise: u8,
    dt1_mul: [u8; 4],
    tl: [u8; 4],
    ks_ar: [u8; 4],
    ame_d1r: [u8; 4],
    dt2_d2r: [u8; 4],
    d1l_rr: [u8; 4],
}

impl ShadowRegs {
    const fn empty() -> Self {
        Self {
            alg_fb: 0xff,
            kc: 0xff,
            kf: 0xff,
            pms_ams: 0,
            lfo_freq: 0,
            amd: 0,
            pmd: 0,
            wave_noise: 0,
            dt1_mul: [0; 4],
            tl: [0x7f; 4],
            ks_ar: [0; 4],
            ame_d1r: [0; 4],
            dt2_d2r: [0; 4],
            d1l_rr: [0; 4],
        }
    }
}

/// Compact (`<= 512 B`) single-channel 4-operator OPM hardware voice for
/// Leviathan's opt-in `FM4` chip lanes.
///
/// Runs the integer YM2151-derived operator/channel pipeline at `55,930.39 Hz`
/// through `roundtrip_ym3012` and reconstructs to the host sample rate via
/// `crate::polyphase::output_kernel`, draining all `32` polyphase FIR taps
/// before idling.
#[derive(Clone, Debug)]
pub struct FmChipVoice {
    ops: [OpmOperator; 4],
    chan: OpmChannel,
    shadow: ShadowRegs,
    custom_patch: Option<OpmChannelPatch>,
    env_counter: u32,
    lfo_counter: u32,
    noise_lfsr: u32,
    noise_counter: u8,
    noise_state: u8,
    lfo_am: u8,
    lfo_noise_curr: u8,
    lfo_noise_next: u8,
    last_lfo_idx: u8,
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

const _: () = assert!(core::mem::size_of::<FmChipVoice>() <= 512);

impl Default for FmChipVoice {
    fn default() -> Self {
        Self::new()
    }
}

impl FmChipVoice {
    pub const fn new() -> Self {
        Self {
            ops: [
                OpmOperator::new(0, 0),
                OpmOperator::new(0, 1),
                OpmOperator::new(0, 2),
                OpmOperator::new(0, 3),
            ],
            chan: OpmChannel::new(),
            shadow: ShadowRegs::empty(),
            custom_patch: None,
            env_counter: 0,
            lfo_counter: 0,
            noise_lfsr: 1,
            noise_counter: 0,
            noise_state: 0,
            lfo_am: 0,
            lfo_noise_curr: 0,
            lfo_noise_next: 0,
            last_lfo_idx: 0,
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
    pub fn ym3012_enabled(&self) -> bool {
        self.ym3012_enabled
    }

    #[inline]
    pub fn set_ym3012_enabled(&mut self, enabled: bool) {
        self.ym3012_enabled = enabled;
    }

    #[inline]
    pub fn patch(&self) -> Option<OpmChannelPatch> {
        self.custom_patch
    }

    /// Installs or clears (`None` -> `FM4` `SoundLock` macro mode) a raw OPM
    /// channel register patch.
    pub fn set_patch(&mut self, patch: Option<OpmChannelPatch>) {
        if self.custom_patch != patch {
            self.custom_patch = patch;
            self.shadow.alg_fb = 0xff;
            self.dirty = true;
        }
    }

    /// Returns `true` once all 4 operators have finished releasing and the
    /// 32-tap polyphase ring buffer has completely drained to zero.
    #[inline]
    pub fn is_idle(&self) -> bool {
        !self.active && usize::from(self.silent_pushed) >= TAPS
    }

    #[inline]
    fn apply_shadow(&mut self, next: ShadowRegs) {
        if self.shadow != next {
            self.shadow = next;
            self.dirty = true;
        }
    }

    fn build_macro_regs(
        &self,
        kc: u8,
        kf: u8,
        lock: &SoundLock,
        calibrated: bool,
        release_on_gate_off: bool,
    ) -> ShadowRegs {
        let decay_norm = lock_param(lock, 0, 0.35).clamp(0.0, 1.0);
        let fm_index = lock_param(lock, 1, 0.35).clamp(0.0, 1.0);
        let alg_slot = (((lock_param(lock, 3, 0.28).clamp(0.0, 0.999)) * 4.0_f32) as usize) & 3;
        let ratio_idx = (((lock_param(lock, 4, 0.45).clamp(0.0, 0.999)) * 10.0_f32) as usize).min(9);
        let mod_decay = lock_param(lock, 5, 0.28).clamp(0.0, 1.0);
        let fb = (((lock_param(lock, 6, 0.20).clamp(0.0, 1.0)) * 7.49_f32) as u8).min(7);

        // Map FM4's 4 topologies onto authentic OPM algorithms:
        // 0: Cascade     -> OPM Alg 0: O1(fb) -> O2 -> O3 -> O4(C)
        // 1: DualPairs   -> OPM Alg 4: (O1(fb) -> O2(C)) + (O3 -> O4(C))
        // 2: TripleStack -> OPM Alg 2: (O1(fb) + (O2 -> O3)) -> O4(C)
        // 3: Additive    -> OPM Alg 7: O1(fb,C) + O2(C) + O3(C) + O4(C)
        let opm_alg: u8 = match alg_slot {
            0 => 0,
            1 => 4,
            2 => 2,
            _ => 7,
        };

        let (mul_m, dt2_m, mul_hi) = FM4_RATIO_SPECS[ratio_idx];
        let (mul_top, dt2_top) = match ratio_idx {
            0 => (1u8, 0u8),
            1 => (1u8, 2u8),
            2 => (2u8, 0u8),
            4 => (3u8, 0u8),
            6 => (4u8, 1u8),
            7 => (6u8, 0u8),
            _ => (mul_hi.min(15), dt2_m),
        };

        // Calibrated detune centers P7 at 0.5 with reciprocal +/- DT1 spread on
        // upper operators while anchoring the base carrier O4 at DT1 = 0.
        let (dt1_o1, dt1_o2, dt1_o3) = if calibrated {
            let bipolar = 2.0_f32 * lock_param(lock, 7, 0.5).clamp(0.0, 1.0) - 1.0_f32;
            let abs_bipolar = if bipolar < 0.0_f32 { -bipolar } else { bipolar };
            let mag = ((abs_bipolar * 3.99_f32) as u8).min(3);
            if mag == 0 {
                (0u8, 0u8, 0u8)
            } else if bipolar >= 0.0_f32 {
                (mag, 4 + mag, mag)
            } else {
                (4 + mag, mag, 4 + mag)
            }
        } else {
            let mag = ((lock_param(lock, 7, 0.12).clamp(0.0, 1.0) * 3.99_f32) as u8).min(3);
            if mag == 0 {
                (0u8, 0u8, 0u8)
            } else {
                (mag, 4 + mag, mag)
            }
        };

        // Carrier & modulator OPM decay rates (higher OPM rate = faster decay).
        let car_d1r = (19.0_f32 - 14.0_f32 * decay_norm).clamp(4.0_f32, 22.0_f32) as u8;
        let mod_d1r = (24.0_f32 - 17.0_f32 * mod_decay).clamp(5.0_f32, 26.0_f32) as u8;
        let car_rr: u8 = if release_on_gate_off {
            13
        } else {
            ((car_d1r >> 1) + 2).clamp(3, 12)
        };
        let mod_rr: u8 = if release_on_gate_off {
            12
        } else {
            ((mod_d1r >> 1) + 2).clamp(3, 12)
        };

        // Modulator TL: 0.75 dB per step (TL=14 is strong index, TL=76 is near-pure sine).
        let mod_tl_base = if fm_index <= 0.002_f32 {
            127u8
        } else {
            ((66.0_f32 - 50.0_f32 * fm_index).clamp(12.0_f32, 96.0_f32)) as u8
        };
        let vel_tl = self.velocity_tl_atten;

        let (tl_ops, d1r_ops, d1l_ops, rr_ops) = match opm_alg {
            0 | 2 => (
                [
                    mod_tl_base.saturating_add(6).min(127),
                    mod_tl_base.saturating_add(3).min(127),
                    mod_tl_base,
                    vel_tl.min(127),
                ],
                [mod_d1r, mod_d1r, mod_d1r, car_d1r],
                [12u8, 12u8, 11u8, 15u8],
                [mod_rr, mod_rr, mod_rr, car_rr],
            ),
            4 => (
                [
                    mod_tl_base.saturating_add(4).min(127),
                    vel_tl.saturating_add(9).min(127),
                    mod_tl_base,
                    vel_tl.saturating_add(4).min(127),
                ],
                [mod_d1r, mod_d1r.min(car_d1r + 3), mod_d1r, car_d1r],
                [12u8, 15u8, 11u8, 15u8],
                [mod_rr, car_rr, mod_rr, car_rr],
            ),
            _ => (
                [
                    vel_tl.saturating_add(16).min(127),
                    vel_tl.saturating_add(13).min(127),
                    vel_tl.saturating_add(10).min(127),
                    vel_tl.saturating_add(6).min(127),
                ],
                [mod_d1r, mod_d1r, car_d1r.saturating_add(2), car_d1r],
                [15u8, 15u8, 15u8, 15u8],
                [car_rr, car_rr, car_rr, car_rr],
            ),
        };

        ShadowRegs {
            alg_fb: ((fb & 7) << 3) | (opm_alg & 7),
            kc,
            kf,
            pms_ams: 0,
            lfo_freq: 0,
            amd: 0,
            pmd: 0,
            wave_noise: 0,
            dt1_mul: [
                (dt1_o1 << 4) | (mul_top & 0x0f),
                (dt1_o2 << 4) | (mul_hi.min(15) & 0x0f),
                (dt1_o3 << 4) | (mul_m & 0x0f),
                1, // O4 base carrier strictly at MUL = 1 (1.0x played fundamental)
            ],
            tl: tl_ops,
            ks_ar: [0x1f, 0x1f, 0x1f, 0x1f], // KS=0, AR=31 instant hardware attack
            ame_d1r: d1r_ops,
            dt2_d2r: [
                ((dt2_top & 3) << 6) | (d1r_ops[0] >> 1),
                ((dt2_m & 3) << 6) | (d1r_ops[1] >> 1),
                ((dt2_m & 3) << 6) | (d1r_ops[2] >> 1),
                d1r_ops[3] >> 1, // O4 carrier DT2=0
            ],
            d1l_rr: [
                (d1l_ops[0] << 4) | (rr_ops[0] & 0x0f),
                (d1l_ops[1] << 4) | (rr_ops[1] & 0x0f),
                (d1l_ops[2] << 4) | (rr_ops[2] & 0x0f),
                (d1l_ops[3] << 4) | (rr_ops[3] & 0x0f),
            ],
        }
    }

    fn build_patch_regs(&self, kc: u8, kf: u8, p: &OpmChannelPatch) -> ShadowRegs {
        let alg = p.alg & 7;
        let alg_ops = u32::from(ALGORITHM_OPS[usize::from(alg)]);
        // Scale velocity attenuation onto carrier operators only, preserving modulator indices.
        let is_carrier = [
            bitfield(alg_ops, 7, 1) != 0,
            bitfield(alg_ops, 8, 1) != 0,
            bitfield(alg_ops, 9, 1) != 0,
            true,
        ];
        let mut dt1_mul = [0u8; 4];
        let mut tl = [0u8; 4];
        let mut ks_ar = [0u8; 4];
        let mut ame_d1r = [0u8; 4];
        let mut dt2_d2r = [0u8; 4];
        let mut d1l_rr = [0u8; 4];

        let mut i = 0usize;
        while i < 4 {
            let op = &p.ops[i];
            dt1_mul[i] = ((op.dt1 & 7) << 4) | (op.mul & 0x0f);
            let base_tl = op.tl & 0x7f;
            tl[i] = if is_carrier[i] {
                base_tl.saturating_add(self.velocity_tl_atten).min(127)
            } else {
                base_tl
            };
            ks_ar[i] = ((op.ks & 3) << 6) | (op.ar & 0x1f);
            ame_d1r[i] = (u8::from(op.am_enable) << 7) | (op.d1r & 0x1f);
            dt2_d2r[i] = ((op.dt2 & 3) << 6) | (op.d2r & 0x1f);
            d1l_rr[i] = ((op.d1l & 0x0f) << 4) | (op.rr & 0x0f);
            i += 1;
        }

        ShadowRegs {
            alg_fb: ((p.fb & 7) << 3) | alg,
            kc,
            kf,
            pms_ams: ((p.pms & 7) << 4) | (p.ams & 3),
            lfo_freq: p.lfo_freq,
            amd: p.amd & 0x7f,
            pmd: p.pmd & 0x7f,
            wave_noise: (u8::from(p.noise_enable) << 7)
                | ((p.noise_freq & 0x1f) << 2)
                | (p.lfo_wave & 3),
            dt1_mul,
            tl,
            ks_ar,
            ame_d1r,
            dt2_d2r,
            d1l_rr,
        }
    }

    fn refresh_slice_caches(&mut self) {
        let block_freq =
            ((u32::from(self.shadow.kc & 0x7f)) << 6) | u32::from((self.shadow.kf >> 2) & 0x3f);
        let keycode = bitfield(block_freq, 8, 5);
        let pm_active = self.shadow.pmd != 0 && ((self.shadow.pms_ams >> 4) & 7) != 0;

        let mut any_active = false;
        let mut i = 0usize;
        while i < 4 {
            let dt1 = u32::from((self.shadow.dt1_mul[i] >> 4) & 7);
            let mul_raw = u32::from(self.shadow.dt1_mul[i] & 0x0f) * 2;
            let multiple = if mul_raw == 0 { 1u8 } else { mul_raw as u8 };
            let detune = detune_adjustment(dt1, keycode) as i8;
            let dt2 = usize::from((self.shadow.dt2_d2r[i] >> 6) & 3);

            let phase_step = if pm_active {
                PHASE_STEP_DYNAMIC
            } else {
                let step = opm_key_code_to_phase_step(block_freq, DETUNE2_DELTA[dt2])
                    .wrapping_add(i32::from(detune) as u32);
                (step.wrapping_mul(u32::from(multiple))) >> 1
            };

            let mut sl = u32::from((self.shadow.d1l_rr[i] >> 4) & 0x0f);
            sl |= (sl + 1) & 0x10;

            let ks = u32::from((self.shadow.ks_ar[i] >> 6) & 3);
            let ksrval = keycode >> (ks ^ 3);
            let ar = u32::from(self.shadow.ks_ar[i] & 0x1f);
            let d1r = u32::from(self.shadow.ame_d1r[i] & 0x1f);
            let d2r = u32::from(self.shadow.dt2_d2r[i] & 0x1f);
            let rr = u32::from(self.shadow.d1l_rr[i] & 0x0f);

            let op = &mut self.ops[i];
            op.cache.block_freq = block_freq as u16;
            op.cache.detune = detune;
            op.cache.multiple = multiple;
            op.cache.phase_step = phase_step;
            op.cache.total_level = (u16::from(self.shadow.tl[i] & 0x7f)) << 3;
            op.cache.eg_sustain = (sl << 5) as u16;
            op.cache.eg_rate[0] = effective_rate(ar * 2, ksrval);
            op.cache.eg_rate[1] = effective_rate(d1r * 2, ksrval);
            op.cache.eg_rate[2] = effective_rate(d2r * 2, ksrval);
            op.cache.eg_rate[3] = effective_rate(rr * 4 + 2, ksrval);

            op.clock_keystate(u8::from(op.keyon_live != 0));
            if op.env_state != EnvelopeState::Release || op.env_attenuation < EG_QUIET {
                any_active = true;
            }
            i += 1;
        }
        self.active = any_active;
        self.dirty = false;
    }

    #[inline]
    fn clock_slice_lfo_and_noise(&mut self) -> i32 {
        let noise_freq = ((self.shadow.wave_noise >> 2) & 0x1f) ^ 0x1f;
        let mut rep = 0;
        while rep < 2 {
            self.noise_lfsr <<= 1;
            let bit17 = (self.noise_lfsr >> 17) & 1;
            let bit14 = (self.noise_lfsr >> 14) & 1;
            self.noise_lfsr |= bit17 ^ bit14 ^ 1;

            let c = self.noise_counter;
            self.noise_counter = c.wrapping_add(1);
            if c >= noise_freq {
                self.noise_counter = 0;
                self.noise_state = ((self.noise_lfsr >> 17) & 1) as u8;
            }
            rep += 1;
        }

        let rate = u32::from(self.shadow.lfo_freq);
        let step = (0x10u32 | (rate & 0x0f)) << ((rate >> 4) & 0x0f);
        self.lfo_counter = self.lfo_counter.wrapping_add(step);
        let lfo = ((self.lfo_counter >> 22) & 0xff) as u8;
        if lfo != self.last_lfo_idx {
            self.lfo_noise_curr = self.lfo_noise_next;
            self.last_lfo_idx = lfo;
        }
        self.lfo_noise_next = ((self.noise_lfsr >> 17) & 0xff) as u8;

        let wave = usize::from(self.shadow.wave_noise & 3);
        let ampm: i32 = if wave < 3 {
            i32::from(LFO_STATIC_WAVEFORMS[wave][usize::from(lfo)])
        } else {
            let n = u16::from(self.lfo_noise_curr);
            i32::from((n | (n << 8)) as i16)
        };

        self.lfo_am = ((((ampm as u32) & 0xff) * u32::from(self.shadow.amd)) >> 7) as u8;
        ((ampm >> 8) * i32::from(self.shadow.pmd)) >> 7
    }

    #[inline]
    fn step_native_opm_sample(&mut self) -> i32 {
        if self.dirty {
            self.refresh_slice_caches();
        }

        self.env_counter = self.env_counter.wrapping_add(1);
        if (self.env_counter & 3) == EG_CLOCK_DIVIDER {
            self.env_counter = self.env_counter.wrapping_add(4 - EG_CLOCK_DIVIDER);
        }

        let lfo_raw_pm = self.clock_slice_lfo_and_noise();

        self.chan.feedback[0] = self.chan.feedback[1];
        self.chan.feedback[1] = self.chan.feedback_in;

        let pm_sens = u32::from((self.shadow.pms_ams >> 4) & 7);
        let mut any_active = false;
        let mut i = 0usize;
        while i < 4 {
            let dt2 = usize::from((self.shadow.dt2_d2r[i] >> 6) & 3);
            let op = &mut self.ops[i];
            if (self.env_counter & 3) == 0 {
                op.clock_envelope(self.env_counter >> 2);
            }
            let mut phase_step = op.cache.phase_step;
            if phase_step == PHASE_STEP_DYNAMIC {
                let mut delta = DETUNE2_DELTA[dt2];
                if pm_sens != 0 {
                    if pm_sens < 6 {
                        delta = delta.wrapping_add(lfo_raw_pm >> (6 - pm_sens));
                    } else {
                        delta = delta.wrapping_add(((lfo_raw_pm as u32) << (pm_sens - 5)) as i32);
                    }
                }
                let raw = opm_key_code_to_phase_step(u32::from(op.cache.block_freq), delta)
                    .wrapping_add(i32::from(op.cache.detune) as u32);
                phase_step = (raw.wrapping_mul(u32::from(op.cache.multiple))) >> 1;
            }
            op.phase = op.phase.wrapping_add(phase_step);
            // A completed one-shot can reach silence in Sustain, not just Release.
            // Noise uses linear attenuation and must drain all the way to zero.
            let quiet = if i == 3 && (self.shadow.wave_noise & 0x80) != 0 { 0x3ff } else { EG_QUIET };
            if op.env_state == EnvelopeState::Attack || op.env_attenuation < quiet {
                any_active = true;
            }
            i += 1;
        }
        self.active = any_active;

        if !self.active {
            self.chan.feedback_in = 0;
            return 0;
        }

        let am_sens = u32::from(self.shadow.pms_ams & 3);
        let am_offset = if am_sens == 0 {
            0
        } else {
            u32::from(self.lfo_am) << (am_sens - 1)
        };

        let compute_op_vol = |op: &OpmOperator, ame: bool, phase: u32| -> i32 {
            if op.env_attenuation > EG_QUIET {
                return 0;
            }
            let sin_att = u32::from(WAVEFORM_SIN[(phase as usize) & (WAVEFORM_LENGTH - 1)]);
            let mut env_att = u32::from(op.env_attenuation);
            if ame {
                env_att += am_offset;
            }
            env_att = (env_att + u32::from(op.cache.total_level)).min(0x3ff) << 2;
            let vol = attenuation_to_volume((sin_att & 0x7fff) + env_att) as i32;
            if (sin_att & 0x8000) != 0 { -vol } else { vol }
        };

        let fb = u32::from((self.shadow.alg_fb >> 3) & 7);
        let mut opmod: i32 = 0;
        if fb != 0 {
            let sum = i32::from(self.chan.feedback[0]) + i32::from(self.chan.feedback[1]);
            opmod = sum >> (10 - fb);
        }

        let p0 = self.ops[0].phase_10bit().wrapping_add(opmod as u32);
        let op1val = compute_op_vol(&self.ops[0], (self.shadow.ame_d1r[0] & 0x80) != 0, p0);
        self.chan.feedback_in = op1val as i16;

        let alg_ops = u32::from(ALGORITHM_OPS[usize::from(self.shadow.alg_fb & 7)]);
        let mut opout = [0i16; 8];
        opout[1] = op1val as i16;

        opmod = i32::from(opout[bitfield(alg_ops, 0, 1) as usize]) >> 1;
        let p1 = self.ops[1].phase_10bit().wrapping_add(opmod as u32);
        opout[2] = compute_op_vol(&self.ops[1], (self.shadow.ame_d1r[1] & 0x80) != 0, p1) as i16;
        opout[5] = opout[1].wrapping_add(opout[2]);

        opmod = i32::from(opout[bitfield(alg_ops, 1, 3) as usize]) >> 1;
        let p2 = self.ops[2].phase_10bit().wrapping_add(opmod as u32);
        opout[3] = compute_op_vol(&self.ops[2], (self.shadow.ame_d1r[2] & 0x80) != 0, p2) as i16;
        opout[6] = opout[1].wrapping_add(opout[3]);
        opout[7] = opout[2].wrapping_add(opout[3]);

        let mut result = if (self.shadow.wave_noise & 0x80) != 0 {
            let mut env_att = u32::from(self.ops[3].env_attenuation);
            if (self.shadow.ame_d1r[3] & 0x80) != 0 {
                env_att += am_offset;
            }
            env_att = (env_att + u32::from(self.ops[3].cache.total_level)).min(0x3ff);
            let nvol = ((env_att ^ 0x3ff) << 1) as i32;
            if (self.noise_state & 1) != 0 { -nvol } else { nvol }
        } else {
            opmod = i32::from(opout[bitfield(alg_ops, 4, 3) as usize]) >> 1;
            let p3 = self.ops[3].phase_10bit().wrapping_add(opmod as u32);
            compute_op_vol(&self.ops[3], (self.shadow.ame_d1r[3] & 0x80) != 0, p3)
        };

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
            result.clamp(-32768, 32767)
        }
    }

    #[inline]
    fn push_ring_sample(&mut self, pcm: i32) {
        if pcm == 0 && !self.active {
            self.silent_pushed = self.silent_pushed.saturating_add(1);
        } else {
            self.silent_pushed = 0;
        }
        // Normalize the signed 16-bit chip bus, not a single operator.
        // Preserve four-carrier headroom without additional nonlinear clipping.
        let sample = pcm as f32 * (1.0_f32 / 32_768.0_f32);
        let idx = usize::from(self.write_pos) & (TAPS - 1);
        self.ring[idx] = sample;
        self.write_pos = (self.write_pos.wrapping_add(1)) & ((TAPS as u8) - 1);
    }

    /// Renders one host-rate sample for Leviathan's `FM4` lane.
    pub fn step(
        &mut self,
        base_hz: f32,
        host_sr: f32,
        gate: bool,
        trigger: Option<f32>,
        lock: &SoundLock,
        calibrated: bool,
        release_on_gate_off: bool,
    ) -> f32 {
        let host = if host_sr.is_finite() {
            host_sr.clamp(8_000.0_f32, 384_000.0_f32)
        } else {
            48_000.0_f32
        };

        if let Some(v) = trigger.filter(|v| v.is_finite() && *v > 0.0) {
            let v = v.clamp(0.0_f32, 1.0_f32);
            // Map linear velocity onto ~24 dB of OPM Total Level (0..=32 steps of 0.75 dB).
            self.velocity_tl_atten = ((1.0_f32 - v) * 28.0_f32) as u8;
            // Force a clean hardware key-off -> key-on transition even on rapid ratchets.
            let mut i = 0usize;
            while i < 4 {
                self.ops[i].key_state = 0;
                self.ops[i].env_state = EnvelopeState::Release;
                self.ops[i].keyon_live = 1;
                i += 1;
            }
            self.key_held = true;
            self.dirty = true;
            self.silent_pushed = 0;
        } else if self.key_held && (trigger.is_some() || (!gate && (release_on_gate_off || self.custom_patch.is_some()))) {
            let mut i = 0usize;
            while i < 4 {
                self.ops[i].keyon_live = 0;
                i += 1;
            }
            self.key_held = false;
            self.dirty = true;
        }

        if self.is_idle() {
            return 0.0_f32;
        }

        let (kc, kf) = hz_to_opm_kc_kf(base_hz);
        let target_regs = match &self.custom_patch {
            Some(patch) => self.build_patch_regs(kc, kf, patch),
            None => self.build_macro_regs(kc, kf, lock, calibrated, release_on_gate_off),
        };
        self.apply_shadow(target_regs);

        if !self.primed {
            self.primed = true;
            self.phase_q32 = 0;
        }

        let ratio = (OPM_SAMPLE_RATE_HZ as f64) / (host as f64);
        let step_q32 = (ratio * 4_294_967_296.0_f64).max(1.0_f64) as u64;

        let kernel = output_kernel(OPM_SAMPLE_RATE_HZ, host);
        let frac = (self.phase_q32 & 0xffff_ffff) as f32 * (1.0_f32 / 4_294_967_296.0_f32);
        let scaled = frac * (PHASES as f32);
        let phase_idx = (scaled as usize).min(PHASES - 1);
        let alpha = scaled - (phase_idx as f32);
        let row0 = &kernel[phase_idx];
        let row1 = &kernel[phase_idx + 1];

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
            let pcm = self.step_native_opm_sample();
            self.push_ring_sample(pcm);
            n += 1;
        }

        acc
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_phase_step_handles_extreme_deltas() {
        for code in [0, 0x3e << 6, 0x7f << 6, u32::MAX] {
            assert_eq!(opm_key_code_to_phase_step(code, i32::MIN), OPM_PHASE_STEP[0] >> 7);
            assert_eq!(opm_key_code_to_phase_step(code, i32::MAX), OPM_PHASE_STEP[767]);
        }
    }

    #[test]
    fn stereo_pan_bits_are_independent_and_center_is_identical() {
        for (pan, l, r) in [(0x40, true, false), (0x80, false, true), (0xc0, true, true), (0, false, false)] {
            let mut c = Ym2151Core::new();
            c.write_reg(0x20, pan | 7);
            c.write_reg(0x28, 0x4a);
            c.write_reg(0x78, 0);
            c.write_reg(0x98, 31);
            c.write_reg(0x08, 0x40);
            let mut peak = [0i32; 2];
            for _ in 0..256 {
                let f = c.generate_sample();
                if l && r { assert_eq!(f[0], f[1]); }
                for ch in 0..2 { peak[ch] = peak[ch].max(f[ch].abs()); }
            }
            assert_eq!(peak[0] > 0, l);
            assert_eq!(peak[1] > 0, r);
        }
    }

    #[test]
    fn zero_velocity_and_invalid_trigger_do_not_start_idle_voice() {
        let mut v = FmChipVoice::new();
        for velocity in [0.0, -1.0, f32::NAN] {
            for i in 0..256 {
                assert_eq!(v.step(440.0,48000.0,true,(i==0).then_some(velocity),&SoundLock::default(),true,true),0.0);
            }
            assert!(v.is_idle());
        }
    }

    #[test]
    fn resampler_does_not_advance_native_clocks_during_priming() {
        let mut core = Ym2151Core::new();
        let mut r = OpmResampler::new(NTSC_CLOCK_HZ);
        core.write_reg(0x10,0xff);
        core.write_reg(0x11,0);
        core.write_reg(0x14,0x05);
        r.next_frame(&mut core,96_000.0);
        assert_eq!(core.read_status() & STATUS_TIMERA,0);
    }

    #[test]
    fn ym3012_roundtrip_matches_dac_and_ymfm_across_full_range() {
        for value in -40_000..=40_000 {
            let expected = if value < -32768 {
                -32768
            } else if value > 32767 {
                32767
            } else {
                let scan = (value ^ (value >> 31)) as u32;
                let lz = (scan << 17).leading_zeros() as i32;
                let exp = (7 - lz).max(1) - 1;
                let mask = (1i32 << exp) - 1;
                (value & !mask) as i16
            };
            assert_eq!(roundtrip_ym3012(value), expected, "value={value}");
            if (-32768..=32767).contains(&value) {
                let word = encode_ym3012_word(value as i16);
                assert_eq!(decode_ym3012_word(word), Some(expected));
            }
        }
    }

    #[test]
    fn hz_to_opm_kc_kf_tracks_concert_a4_and_stays_monotonic() {
        let (kc_a4, kf_a4) = hz_to_opm_kc_kf(440.0_f32);
        assert_eq!(kc_a4, 0x4a);
        assert!(kf_a4 <= 4, "kf_a4={kf_a4}");

        let (kc_c4, _) = hz_to_opm_kc_kf(261.625_58_f32);
        assert_eq!(kc_c4, 0x3e);

        let mut prev_step = 0u32;
        for midi in 24..=108 {
            let hz = 440.0_f32 * 2.0_f32.powf((midi as f32 - 69.0_f32) / 12.0_f32);
            let (kc, kf) = hz_to_opm_kc_kf(hz);
            let block_freq = (u32::from(kc) << 6) | u32::from(kf >> 2);
            let step = opm_key_code_to_phase_step(block_freq, 0);
            assert!(step >= prev_step, "midi={midi} step={step} prev={prev_step}");
            prev_step = step;
        }

        assert_eq!(hz_to_opm_kc_kf(0.0_f32), (0, 0));
        assert_eq!(hz_to_opm_kc_kf(-50.0_f32), (0, 0));
        assert_eq!(hz_to_opm_kc_kf(f32::NAN), (0, 0));
        assert_eq!(hz_to_opm_kc_kf(f32::INFINITY), (0, 0));
    }

    #[test]
    fn ym2151_and_ym2164_differ_by_2x_on_timer_b_period() {
        #[derive(Default)]
        struct CaptureTimers {
            last: [i32; 2],
            irqs: usize,
            ct: u8,
        }
        impl OpmCallbacks for CaptureTimers {
            fn set_timer(&mut self, timer: usize, duration_in_clocks: i32) {
                self.last[timer] = duration_in_clocks;
            }
            fn update_irq(&mut self, asserted: bool) {
                if asserted {
                    self.irqs += 1;
                }
            }
            fn write_io(&mut self, _port: u8, data: u8) {
                self.ct = data;
            }
        }

        let mut opm = Ym2151Core::with_variant(OpmVariant::Ym2151);
        let mut opp = Ym2151Core::with_variant(OpmVariant::Ym2164);
        let mut cb_opm = CaptureTimers::default();
        let mut cb_opp = CaptureTimers::default();

        opm.write_reg_with(0x12, 200, &mut cb_opm);
        opp.write_reg_with(0x12, 200, &mut cb_opp);
        opm.write_reg_with(0x14, 0x0f, &mut cb_opm);
        opp.write_reg_with(0x14, 0x0f, &mut cb_opp);

        assert_eq!(cb_opm.last[0], cb_opp.last[0]);
        assert_eq!(cb_opp.last[1], cb_opm.last[1] * 2);

        opm.write_reg_with(0x1b, 0xc2, &mut cb_opm);
        assert_eq!(cb_opm.ct, 0x03);
        assert_eq!(opm.ct_outputs(), 0x03);

        opm.timer_expired_with(0, &mut cb_opm);
        assert_ne!(opm.read_status() & STATUS_TIMERA, 0);
        assert!(opm.irq_asserted());
        assert_eq!(cb_opm.irqs, 1);
    }

    #[test]
    fn csm_mode_triggers_all_eight_channels_on_timer_a_expiry() {
        let mut core = Ym2151Core::new();
        for ch in 0..8u8 {
            core.write_reg(0x20 + ch, 0xc7); // L+R, Alg 7
            core.write_reg(0x28 + ch, 0x4a); // A4
            core.write_reg(0x60 + ch, 0x10); // O1 TL=16
            core.write_reg(0x80 + ch, 0x1f); // O1 AR=31
            core.write_reg(0xe0 + ch, 0x08); // O1 RR=8
        }
        core.write_reg(0x10, 0xff);
        core.write_reg(0x11, 0x02); // Timer A = 1022 -> 2 FM samples
        core.write_reg(0x14, 0x85); // CSM + Enable A + Load A

        let mut peak = 0i32;
        for _ in 0..64 {
            let s = core.generate_sample_timed();
            peak = peak.max(s[0].abs()).max(s[1].abs());
        }
        assert!(peak > 4_000, "CSM should have triggered audio, peak={peak}");
    }

    #[test]
    fn channel_7_operator_31_renders_lfsr_noise_when_enabled() {
        let mut core = Ym2151Core::new();
        core.write_reg(0x0f, 0x88); // Noise enable, freq=8
        core.write_reg(0x27, 0xc0); // Ch 7 L+R, Alg 0 (carrier is Op 31 = O4)
        core.write_reg(0x7f, 0x08); // Op 31 TL=8
        core.write_reg(0x9f, 0x1f); // Op 31 AR=31
        core.write_reg(0xff, 0x07); // Op 31 RR=7
        core.write_reg(0x08, 0x47); // Key on O4 (bit 6) on Ch 7

        let mut pos = 0usize;
        let mut neg = 0usize;
        for _ in 0..256 {
            let [l, r] = core.generate_sample();
            assert_eq!(l, r);
            if l > 0 {
                pos += 1;
            } else if l < 0 {
                neg += 1;
            }
        }
        assert!(pos > 32 && neg > 32, "pos={pos} neg={neg}");
    }

    #[test]
    fn ym3012_bypass_exposes_unquantized_lsb_detail_and_core_is_deterministic() {
        let setup = |ym3012: bool| {
            let mut c = Ym2151Core::new();
            c.set_ym3012_enabled(ym3012);
            c.write_reg(0x20, 0xc4); // Alg 4
            c.write_reg(0x28, 0x4a);
            c.write_reg(0x60, 0x18);
            c.write_reg(0x70, 0x18);
            c.write_reg(0x68, 0x14);
            c.write_reg(0x78, 0x02); // loud carrier > 4096 so YM3012 drops low 3..4 bits
            for op in [0u8, 8, 16, 24] {
                c.write_reg(0x80 + op, 0x1f);
                c.write_reg(0xe0 + op, 0x28);
            }
            c.write_reg(0x08, 0x78);
            c
        };
        let mut quant_a = setup(true);
        let mut quant_b = setup(true);
        let mut raw = setup(false);
        let mut diffs = 0usize;
        for _ in 0..512 {
            let qa = quant_a.generate_sample();
            let qb = quant_b.generate_sample();
            let rw = raw.generate_sample();
            assert_eq!(qa, qb);
            assert_eq!(qa[0], i32::from(roundtrip_ym3012(rw[0])));
            if qa[0] != rw[0] {
                diffs += 1;
            }
        }
        assert!(diffs > 100, "YM3012 truncation should alter loud carrier LSBs, diffs={diffs}");
    }

    #[test]
    fn opm_resampler_handles_ntsc_x68000_upsample_downsample_and_nan_rates() {
        let mut core = Ym2151Core::new();
        core.write_reg(0x20, 0xc7);
        core.write_reg(0x28, 0x4a);
        core.write_reg(0x78, 0x08);
        core.write_reg(0x98, 0x1f);
        core.write_reg(0x08, 0x40);

        let mut resampler = OpmResampler::new(NTSC_CLOCK_HZ);
        for &sr in &[8_000.0_f32, 44_100.0_f32, 48_000.0_f32, 96_000.0_f32] {
            let mut energy = 0.0_f32;
            for _ in 0..256 {
                let [l, r] = resampler.next_frame(&mut core, sr);
                assert!(l.is_finite() && r.is_finite());
                energy += l.abs() + r.abs();
            }
            assert!(energy > 0.5_f32, "sr={sr} energy={energy}");
        }

        resampler.set_master_clock_hz(X68000_CLOCK_HZ);
        assert_eq!(resampler.master_clock_hz(), X68000_CLOCK_HZ);
        let [l_nan, r_nan] = resampler.next_frame(&mut core, f32::NAN);
        assert!(l_nan.is_finite() && r_nan.is_finite());
    }

    #[test]
    fn fm_chip_voice_drains_polyphase_history_honors_patch_and_sanitizes_inputs() {
        let mut voice = FmChipVoice::new();
        let lock = SoundLock::default();
        let mut peak = 0.0_f32;
        for i in 0..2_400 {
            let trig = if i == 0 { Some(1.0_f32) } else { None };
            let gate = i < 600;
            let s = voice.step(220.0_f32, 48_000.0_f32, gate, trig, &lock, true, true);
            assert!(s.is_finite(), "non-finite sample at {i}");
            peak = peak.max(s.abs());
        }
        assert!(peak > 0.02_f32, "peak={peak}");

        for _ in 0..24_000 {
            let s = voice.step(220.0_f32, 48_000.0_f32, false, None, &lock, true, true);
            assert!(s.is_finite());
        }
        assert!(voice.is_idle());
        assert_eq!(
            voice.step(220.0_f32, 48_000.0_f32, false, None, &lock, true, true),
            0.0_f32
        );

        let mut patch = OpmChannelPatch::default();
        patch.alg = 0;
        patch.fb = 5;
        voice.set_patch(Some(patch));
        let mut patch_peak = 0.0_f32;
        for i in 0..512 {
            let trig = if i == 0 { Some(0.9_f32) } else { None };
            let s = voice.step(330.0_f32, 44_100.0_f32, true, trig, &lock, true, true);
            assert!(s.is_finite());
            patch_peak = patch_peak.max(s.abs());
        }
        assert!(patch_peak > 0.02_f32, "patch_peak={patch_peak}");

        for bad_sr in [0.0_f32, -48_000.0_f32, f32::NAN, f32::INFINITY] {
            let s = voice.step(f32::NAN, bad_sr, true, Some(f32::NAN), &lock, true, true);
            assert!(s.is_finite());
        }
    }
}
