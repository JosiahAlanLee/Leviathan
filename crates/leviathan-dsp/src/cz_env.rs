// SPDX-License-Identifier: BSD-3-Clause
// Allocation-free 8-stage DCO/DCW/DCA Casio CZ envelope controller
// driven by `Upd933IrqCallback`, zero-allocation Casio CZ-101/CZ-1 SysEx
// tone decoder, curated factory-style patches, and Leviathan CZPD
// chip-mode voice driver.
//
// Envelope rate/level/key-follow tables and 263/264-byte SysEx nibble layout
// follow the Casio Guidebook for MIDI (Nov. 1985, pp. 19-33) and Casio CZ-1
// MIDI Specification (REQUEST 1 compatibility format, pp. 82-98).
// Panel mappings, key follow and vibrato curves are provisional, not measured hardware parity.

use super::upd933::{
    czpd_wave_and_window, decode_irq_status, env_rate, env_target, fast_exp2_f32,
    hz_to_pitch_reg, linear_to_dca_level, mod_reg_for_even_voice, rate_code_for_delta,
    rate_code_for_step, CzSincResampler, Upd933Core, Upd933IrqCallback, Upd933IrqEnv,
    DCA_TARGET_SHIFT, DCO_TARGET_SHIFT, DCW_TARGET_SHIFT, MASTER_CLOCK_HZ, VOICE_COUNT,
};

/// Maximum envelope stages per Casio CZ DCO, DCW, or DCA envelope.
pub const MAX_CZ_STAGES: usize = 8;

/// Control-rate update interval in native `40 kHz` chip samples (`64` samples = `1.6 ms`),
/// matching the Casio CZ MCU control tick for delayed vibrato and live macro tracking.
const CONTROL_TICK_SAMPLES: u8 = 64;

// ============================================================================
// Casio CZ 8-Stage Envelope, Line & Tone Specifications
// ============================================================================

/// Compact 8-stage Casio CZ envelope (`18` bytes, `Copy`, `#![no_std]`).
///
/// - `rate[0..8]` and `level[0..8]` use Casio's `0..=99` front-panel scale by
///   default (or direct `0..=127` hardware register codes when `CzTonePatch::raw_hw_codes`
///   is set).
/// - `end` (`0..=7`) selects the final active stage (`1..=8` stages total). On
///   hardware, stage `end` always targets level `0`.
/// - `sustain` (`-1` = none / free-running one-shot; `0..=7` = sustain hold stage
///   `<= end`) holds the envelope while gate is high without asserting `RQ`, then
///   jumps to `min(end, sustain + 1)` on `note_off`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CzEnvSpec {
    pub rate: [u8; MAX_CZ_STAGES],
    pub level: [u8; MAX_CZ_STAGES],
    pub end: u8,
    pub sustain: i8,
}

impl Default for CzEnvSpec {
    #[inline]
    fn default() -> Self {
        Self::inactive()
    }
}

impl CzEnvSpec {
    /// Inactive 1-stage zero envelope (default for unused DCO pitch envelopes).
    pub const fn inactive() -> Self {
        Self {
            rate: [99, 50, 50, 50, 50, 50, 50, 50],
            level: [0; MAX_CZ_STAGES],
            end: 0,
            sustain: -1,
        }
    }

    /// Classic 3-stage Attack -> Decay(Sustain) -> Release CZ envelope (`0..=99` units).
    pub const fn adsr(attack_rate: u8, decay_rate: u8, sustain_level: u8, release_rate: u8) -> Self {
        Self {
            rate: [attack_rate, decay_rate, release_rate, 50, 50, 50, 50, 50],
            level: [99, sustain_level, 0, 0, 0, 0, 0, 0],
            end: 2,
            sustain: 1,
        }
    }

    /// Arbitrary 1-to-8 stage multi-segment Casio CZ envelope (`0..=99` units).
    pub const fn stages(
        rate: [u8; MAX_CZ_STAGES],
        level: [u8; MAX_CZ_STAGES],
        sustain: Option<u8>,
        end: u8,
    ) -> Self {
        let clamped_end = if end > 7 { 7 } else { end };
        let sus = match sustain {
            Some(s) => {
                let cs = if s > clamped_end { clamped_end } else { s };
                cs as i8
            }
            None => -1,
        };
        Self {
            rate,
            level,
            end: clamped_end,
            sustain: sus,
        }
    }

    #[inline]
    pub const fn sustain_step(&self) -> Option<u8> {
        if self.sustain >= 0 && (self.sustain as u8) <= self.end {
            Some(self.sustain as u8)
        } else {
            None
        }
    }
}

/// Converts a Casio `0..=99` front-panel envelope rate into the uPD933's 7-bit
/// rate register code (`0..=127`).
#[inline]
pub const fn cz_rate_to_hw(kind: Upd933IrqEnv, value: u8) -> u8 {
    let v = if value > 99 { 99 } else { value } as u32;
    match kind {
        Upd933IrqEnv::Dco => ((127 * v) / 99) as u8,
        Upd933IrqEnv::Dcw => (8 + (119 * v) / 99) as u8,
        Upd933IrqEnv::Dca => ((119 * v) / 99) as u8,
    }
}

/// Converts a Casio `0..=99` front-panel envelope level into the uPD933's 7-bit
/// level register code (`0..=127`).
#[inline]
pub const fn cz_level_to_hw(kind: Upd933IrqEnv, value: u8) -> u8 {
    let v = if value > 99 { 99 } else { value } as u32;
    match kind {
        Upd933IrqEnv::Dca => v as u8,
        Upd933IrqEnv::Dcw => ((127 * v) / 99) as u8,
        Upd933IrqEnv::Dco => {
            if v < 64 {
                v as u8
            } else {
                (v + 4) as u8
            }
        }
    }
}

/// Inverse lookup mapping a 7-bit hardware rate/level code (`0..=127`) back to
/// Casio's `0..=99` panel scale when decoding SysEx dumps.
#[inline]
pub const fn cz_from_hw_code(kind: Upd933IrqEnv, code: u8, is_rate: bool) -> u8 {
    let target = (code & 0x7f) as i32;
    let mut best = 0u8;
    let mut best_dist = 10_000i32;
    let mut i = 0u8;
    while i < 100 {
        let mapped = if is_rate {
            cz_rate_to_hw(kind, i) as i32
        } else {
            cz_level_to_hw(kind, i) as i32
        };
        let d = (mapped - target).abs();
        if d < best_dist {
            best_dist = d;
            best = i;
        }
        i += 1;
    }
    best
}

/// Single Casio CZ oscillator line (`Line 1` or `Line 2`, `60` bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CzLineSpec {
    /// Envelopes indexed by `Upd933IrqEnv as usize`: `[0] = DCO, [1] = DCW, [2] = DCA`.
    pub env: [CzEnvSpec; 3],
    pub wave: u8,
    pub second_wave: u8,
    pub window: u8,
    pub alternate: bool,
    pub dca_key: u8,
    pub dcw_key: u8,
}

impl Default for CzLineSpec {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl CzLineSpec {
    pub const fn new() -> Self {
        Self {
            env: [
                CzEnvSpec::inactive(),
                CzEnvSpec::adsr(99, 55, 22, 50),
                CzEnvSpec::adsr(88, 60, 85, 52),
            ],
            wave: 0,
            second_wave: 0,
            window: 0,
            alternate: false,
            dca_key: 0,
            dcw_key: 0,
        }
    }

    #[inline]
    pub const fn wave_register_word(&self) -> u16 {
        let w0 = (self.wave & 7) as u16;
        let w1 = (self.second_wave & 7) as u16;
        let alt = if self.alternate { 1u16 << 9 } else { 0 };
        let win = (self.window & 7) as u16;
        (w0 << 13) | (w1 << 10) | alt | (win << 6)
    }
}

/// Complete dual-line Casio CZ tone patch (`136` bytes, `Copy`, `#![no_std]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CzTonePatch {
    pub line: [CzLineSpec; 2],
    /// Line select: `0` = Line 1, `1` = Line 2, `2` = 1 + 1', `3` = 1 + 2'.
    pub mode: u8,
    /// Octave shift (`-1`, `0`, or `+1`).
    pub octave: i8,
    /// Detune polarity (`-1` or `+1`).
    pub detune_sign: i8,
    /// Detune coarse semitones (`0..=47`).
    pub detune_semi: u8,
    /// Detune fine steps (`0..=60`, in `1/60` semitone units = `~1.67` cents).
    pub detune_fine: u8,
    /// Modulation mode: `0` = Off, `1` = Ring, `2` = Noise.
    pub mod_mode: u8,
    /// Hardware `mute_other` bit (cancels dry odd carrier on bus during Ring/Noise).
    pub mute_other: bool,
    /// Hardware `pitch_mod` override (`0` = normal, `2` = cross-voice pitch mod, `3` = noise).
    pub chip_pitch_mod: u8,
    /// Vibrato waveform (`0` = Triangle, `1` = Saw Up, `2` = Saw Down, `3` = Square).
    pub vib_wave: u8,
    pub vib_delay: u8,
    pub vib_rate: u8,
    pub vib_depth: u8,
    /// When true, `CzEnvSpec::rate` and `level` are already raw `0..=127` chip codes.
    pub raw_hw_codes: bool,
}

impl Default for CzTonePatch {
    #[inline]
    fn default() -> Self {
        Self::preset(CzPreset::BrassEnsemble)
    }
}

/// Errors returned by the zero-allocation Casio CZ-101 / CZ-1 SysEx decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CzSysexError {
    InvalidFrameLength,
    InvalidSysexHeader,
    InvalidNibbleData,
    InvalidHeaderOrDetune,
    InvalidVibrato,
    InvalidKeyFollow,
    EnvelopeEndOutOfRange,
    MultipleSustainPoints,
    InvalidLane,
}

#[inline]
const fn fine_code_sysex(fine: u8) -> u8 {
    let f = if fine > 60 { 60 } else { fine };
    if f == 0 {
        0
    } else {
        f + ((f - 1) / 15)
    }
}

impl CzTonePatch {
    #[inline]
    pub const fn is_paired(&self) -> bool {
        self.mode >= 2
    }

    /// Decodes a 128-byte unpacked Casio CZ REQUEST 1 tone payload (`# [no_std]`, zero alloc).
    pub fn from_payload_128(p: &[u8; 128]) -> Result<Self, CzSysexError> {
        if p[0] > 11 || (p[0] & 12) == 12 || p[1] > 1 || p[3] > 47 || (p[2] & 3) != 0 {
            return Err(CzSysexError::InvalidHeaderOrDetune);
        }
        let mode = p[0] & 3;
        let raw_oct = (p[0] >> 2) & 3;
        let octave = if raw_oct == 2 { -1 } else { raw_oct as i8 };
        let detune_sign = if (p[1] & 1) != 0 { -1 } else { 1 };
        let detune_semi = p[3] & 63;

        let raw_fine = p[2] >> 2;
        let mut detune_fine = 0u8;
        let mut i = 0u8;
        while i <= 60 {
            let d_cand = (fine_code_sysex(i) as i32 - raw_fine as i32).abs();
            let d_best = (fine_code_sysex(detune_fine) as i32 - raw_fine as i32).abs();
            if d_cand < d_best {
                detune_fine = i;
            }
            i += 1;
        }

        let vib_wave = match p[4] {
            8 => 0,
            4 => 1,
            32 => 2,
            2 => 3,
            _ => return Err(CzSysexError::InvalidVibrato),
        };
        if p[5] > 99 || p[8] > 99 || p[11] > 99 {
            return Err(CzSysexError::InvalidVibrato);
        }

        let mut lines = [CzLineSpec::new(), CzLineSpec::new()];
        let mut mod_mode = 0u8;
        let mut mute_other = false;
        let mut chip_pitch_mod = 0u8;

        let mut l = 0usize;
        while l < 2 {
            let off = 14 + 57 * l;
            let w = u16::from(p[off]) | (u16::from(p[off + 1]) << 8);
            lines[l].wave = ((w >> 13) & 7) as u8;
            lines[l].second_wave = ((w >> 10) & 7) as u8;
            lines[l].alternate = (w & 512) != 0;
            lines[l].window = ((w >> 6) & 7) as u8;

            if l == 0 {
                mod_mode = if (w & 32) != 0 {
                    1
                } else if (w & 24) == 24 {
                    2
                } else {
                    0
                };
                mute_other = (w & 4) != 0;
                chip_pitch_mod = if ((w >> 3) & 3) == 2 { 2 } else { 0 };
            }

            let dca_key = p[off + 2];
            let dcw_key = p[off + 4];
            if dca_key > 9 || dcw_key > 9 {
                return Err(CzSysexError::InvalidKeyFollow);
            }
            lines[l].dca_key = dca_key;
            lines[l].dcw_key = dcw_key;

            // Payload stores DCA (order 0 -> env 2), DCW (order 1 -> env 1), DCO (order 2 -> env 0)
            let mut order = 0usize;
            while order < 3 {
                let env_idx = 2 - order;
                let base = off + 6 + 17 * order;
                let end = p[base];
                if end > 7 {
                    return Err(CzSysexError::EnvelopeEndOutOfRange);
                }
                let mut sustain: i8 = -1;
                let mut rates = [0u8; MAX_CZ_STAGES];
                let mut levels = [0u8; MAX_CZ_STAGES];
                let mut step = 0usize;
                while step < MAX_CZ_STAGES {
                    let r_byte = p[base + 1 + step * 2];
                    let l_byte = p[base + 2 + step * 2];
                    // Preserve chip codes exactly, including codes not reachable from panel values.
                    rates[step] = r_byte & 0x7f;
                    levels[step] = l_byte & 0x7f;
                    if (l_byte & 0x80) != 0 {
                        if sustain != -1 {
                            return Err(CzSysexError::MultipleSustainPoints);
                        }
                        if step > end as usize { return Err(CzSysexError::EnvelopeEndOutOfRange); }
                        sustain = step as i8;
                    }
                    step += 1;
                }
                lines[l].env[env_idx] = CzEnvSpec {
                    rate: rates,
                    level: levels,
                    end,
                    sustain,
                };
                order += 1;
            }
            l += 1;
        }

        Ok(Self {
            line: lines,
            mode,
            octave,
            detune_sign,
            detune_semi,
            detune_fine,
            mod_mode,
            mute_other,
            chip_pitch_mod,
            vib_wave,
            vib_delay: p[5],
            vib_rate: p[8],
            vib_depth: p[11],
            raw_hw_codes: true,
        })
    }

    /// Decodes a standard `263`-byte (`0x30` tone dump) or `264`-byte (`0x20`
    /// bank receive request) Casio CZ-101 / CZ-1000 / CZ-5000 / CZ-1 SysEx
    /// message in `#![no_std]` with zero heap allocations.
    pub fn from_sysex(data: &[u8]) -> Result<Self, CzSysexError> {
        let start = if data.len() == 263 && data[5] == 0x30 {
            6usize
        } else if data.len() == 264 && data[5] == 0x20 && data[6] <= 0x60 {
            7usize
        } else {
            return Err(CzSysexError::InvalidFrameLength);
        };

        if data[0] != 0xf0
            || data[1] != 0x44
            || data[2] != 0x00
            || data[3] != 0x00
            || (data[4] & 0xf0) != 0x70
            || data[data.len() - 1] != 0xf7
        {
            return Err(CzSysexError::InvalidSysexHeader);
        }

        // REQUEST 1 uses low nibble first. Do not guess alternate ordering.
        let mut payload = [0u8; 128];
        for i in 0..128 {
            let a = data[start + 2 * i];
            let b = data[start + 2 * i + 1];
            if a > 15 || b > 15 { return Err(CzSysexError::InvalidNibbleData); }
            payload[i] = a | (b << 4);
        }
        Self::from_payload_128(&payload)
    }

    /// Encodes this tone into a `263`-byte Casio CZ-101 `0x30` SysEx dump (`# [no_std]`).
    pub fn to_sysex_263(&self, midi_channel: u8) -> [u8; 263] {
        let mut p = [0u8; 128];
        let oct_bits = if self.octave < 0 {
            2u8
        } else if self.octave > 0 {
            1u8
        } else {
            0u8
        };
        p[0] = (self.mode & 3) | (oct_bits << 2);
        p[1] = u8::from(self.detune_sign < 0);
        p[2] = fine_code_sysex(self.detune_fine) << 2;
        p[3] = if self.detune_semi > 47 {
            47
        } else {
            self.detune_semi
        };
        p[4] = match self.vib_wave & 3 {
            0 => 8,
            1 => 4,
            2 => 32,
            _ => 2,
        };
        p[5] = self.vib_delay.min(99);
        p[8] = self.vib_rate.min(99);
        p[11] = self.vib_depth.min(99);

        const AMP_KEY_TABLE: [u8; 10] = [0, 8, 17, 26, 36, 47, 58, 69, 82, 95];
        const WAVE_KEY_TABLE: [u8; 10] = [0, 31, 44, 57, 70, 83, 96, 110, 146, 255];

        let mut l = 0usize;
        while l < 2 {
            let at = 14 + 57 * l;
            let line = &self.line[l];
            let mut w = line.wave_register_word();
            if l == 0 {
                w |= match self.mod_mode {
                    1 => 32,
                    2 => 24,
                    _ => 0,
                };
                if self.mute_other {
                    w |= 4;
                }
                if self.chip_pitch_mod != 0 {
                    w = (w & !0x18) | (u16::from(self.chip_pitch_mod & 3) << 3);
                }
            }
            p[at] = (w & 0xff) as u8;
            p[at + 1] = (w >> 8) as u8;
            let ak = line.dca_key.min(9);
            let wk = line.dcw_key.min(9);
            p[at + 2] = ak;
            p[at + 3] = AMP_KEY_TABLE[ak as usize];
            p[at + 4] = wk;
            p[at + 5] = WAVE_KEY_TABLE[wk as usize];

            let mut order = 0usize;
            while order < 3 {
                let env_idx = 2 - order;
                let kind = match env_idx {
                    0 => Upd933IrqEnv::Dco,
                    1 => Upd933IrqEnv::Dcw,
                    _ => Upd933IrqEnv::Dca,
                };
                let env = &line.env[env_idx];
                let base = at + 6 + 17 * order;
                let end = env.end.min(7);
                p[base] = end;
                let mut prev_lvl = 0u8;
                let mut step = 0usize;
                while step < MAX_CZ_STAGES {
                    let idx = base + 1 + step * 2;
                    let r = if self.raw_hw_codes {
                        env.rate[step] & 0x7f
                    } else {
                        cz_rate_to_hw(kind, env.rate[step])
                    };
                    let lvl = if (step as u8) == end {
                        0
                    } else if self.raw_hw_codes {
                        env.level[step] & 0x7f
                    } else {
                        cz_level_to_hw(kind, env.level[step])
                    };
                    let shift = match kind { Upd933IrqEnv::Dco => DCO_TARGET_SHIFT, Upd933IrqEnv::Dcw => DCW_TARGET_SHIFT, Upd933IrqEnv::Dca => DCA_TARGET_SHIFT };
                    let pitch = kind == Upd933IrqEnv::Dco;
                    p[idx] = r | (if env_target(u16::from(lvl), shift, pitch) < env_target(u16::from(prev_lvl), shift, pitch) { 0x80 } else { 0 });
                    p[idx + 1] = lvl | (if env.sustain == (step as i8) { 0x80 } else { 0 });
                    prev_lvl = lvl;
                    step += 1;
                }
                order += 1;
            }
            l += 1;
        }

        let mut out = [0u8; 263];
        out[0] = 0xf0;
        out[1] = 0x44;
        out[2] = 0x00;
        out[3] = 0x00;
        out[4] = 0x70 | (midi_channel & 0x0f);
        out[5] = 0x30;
        let mut i = 0usize;
        while i < 128 {
            out[6 + 2 * i] = p[i] & 0x0f;
            out[6 + 2 * i + 1] = p[i] >> 4;
            i += 1;
        }
        out[262] = 0xf7;
        out
    }

    /// Returns one of six curated multi-segment Casio CZ factory-style patches.
    pub const fn preset(preset: CzPreset) -> Self {
        match preset {
            CzPreset::BrassEnsemble => Self {
                line: [
                    CzLineSpec {
                        env: [
                            // 2-stage lip pitch blip on attack
                            CzEnvSpec::stages(
                                [88, 72, 50, 50, 50, 50, 50, 50],
                                [14, 0, 0, 0, 0, 0, 0, 0],
                                None,
                                1,
                            ),
                            // 6-stage brass blat -> dip -> warm swell -> release
                            CzEnvSpec::stages(
                                [78, 64, 42, 36, 52, 46, 50, 50],
                                [94, 58, 76, 70, 30, 0, 0, 0],
                                Some(3),
                                5,
                            ),
                            CzEnvSpec::stages(
                                [80, 68, 45, 50, 44, 50, 50, 50],
                                [99, 88, 92, 38, 0, 0, 0, 0],
                                Some(2),
                                4,
                            ),
                        ],
                        wave: 0, // Saw
                        second_wave: 0,
                        window: 0,
                        alternate: false,
                        dca_key: 2,
                        dcw_key: 3,
                    },
                    CzLineSpec {
                        env: [
                            CzEnvSpec::inactive(),
                            CzEnvSpec::stages(
                                [74, 60, 40, 48, 50, 50, 50, 50],
                                [88, 62, 72, 0, 0, 0, 0, 0],
                                Some(2),
                                3,
                            ),
                            CzEnvSpec::stages(
                                [76, 65, 48, 42, 50, 50, 50, 50],
                                [95, 86, 34, 0, 0, 0, 0, 0],
                                Some(1),
                                3,
                            ),
                        ],
                        wave: 5, // Saw-Pulse
                        second_wave: 0,
                        window: 0,
                        alternate: false,
                        dca_key: 2,
                        dcw_key: 4,
                    },
                ],
                mode: 3, // 1 + 2'
                octave: 0,
                detune_sign: 1,
                detune_semi: 0,
                detune_fine: 7,
                mod_mode: 0,
                mute_other: false,
                chip_pitch_mod: 0,
                vib_wave: 0,
                vib_delay: 38,
                vib_rate: 56,
                vib_depth: 12,
                raw_hw_codes: false,
            },
            CzPreset::ResoSweepBell => Self {
                line: [
                    CzLineSpec {
                        env: [
                            CzEnvSpec::inactive(),
                            // Full 8-stage bouncing resonance sweep (one-shot, no sustain)
                            CzEnvSpec::stages(
                                [96, 56, 62, 52, 58, 48, 44, 38],
                                [98, 42, 82, 34, 66, 24, 48, 0],
                                None,
                                7,
                            ),
                            // 8-stage shimmering bell echo tail
                            CzEnvSpec::stages(
                                [99, 60, 58, 54, 52, 48, 44, 34],
                                [99, 72, 84, 54, 66, 38, 46, 0],
                                None,
                                7,
                            ),
                        ],
                        wave: 6, // Resonance
                        second_wave: 6,
                        window: 2, // Reso 2 (Triangle window)
                        alternate: false,
                        dca_key: 4,
                        dcw_key: 2,
                    },
                    CzLineSpec {
                        env: [
                            CzEnvSpec::inactive(),
                            CzEnvSpec::stages(
                                [95, 50, 44, 38, 50, 50, 50, 50],
                                [85, 45, 20, 0, 0, 0, 0, 0],
                                None,
                                3,
                            ),
                            CzEnvSpec::stages(
                                [99, 58, 46, 35, 50, 50, 50, 50],
                                [92, 60, 32, 0, 0, 0, 0, 0],
                                None,
                                3,
                            ),
                        ],
                        wave: 4, // Double Sine
                        second_wave: 0,
                        window: 0,
                        alternate: false,
                        dca_key: 5,
                        dcw_key: 3,
                    },
                ],
                mode: 3,
                octave: 0,
                detune_sign: 1,
                detune_semi: 7,
                detune_fine: 12,
                mod_mode: 1, // Hardware Ring Mod
                mute_other: false,
                chip_pitch_mod: 0,
                vib_wave: 0,
                vib_delay: 24,
                vib_rate: 60,
                vib_depth: 8,
                raw_hw_codes: false,
            },
            CzPreset::ElectricPiano8Stage => Self {
                line: [
                    CzLineSpec {
                        env: [
                            CzEnvSpec::inactive(),
                            CzEnvSpec::stages(
                                [98, 72, 42, 34, 48, 50, 50, 50],
                                [90, 44, 24, 14, 0, 0, 0, 0],
                                Some(3),
                                4,
                            ),
                            CzEnvSpec::stages(
                                [99, 76, 40, 30, 52, 50, 50, 50],
                                [99, 78, 62, 40, 0, 0, 0, 0],
                                Some(2),
                                4,
                            ),
                        ],
                        wave: 4, // Double Sine tine + body
                        second_wave: 2,
                        window: 0,
                        alternate: true,
                        dca_key: 4,
                        dcw_key: 6,
                    },
                    CzLineSpec {
                        env: [
                            CzEnvSpec::inactive(),
                            CzEnvSpec::stages(
                                [96, 64, 38, 46, 50, 50, 50, 50],
                                [68, 28, 12, 0, 0, 0, 0, 0],
                                Some(2),
                                3,
                            ),
                            CzEnvSpec::stages(
                                [98, 70, 36, 50, 50, 50, 50, 50],
                                [88, 64, 0, 0, 0, 0, 0, 0],
                                Some(1),
                                2,
                            ),
                        ],
                        wave: 2, // Pulse
                        second_wave: 0,
                        window: 0,
                        alternate: false,
                        dca_key: 4,
                        dcw_key: 5,
                    },
                ],
                mode: 3,
                octave: 0,
                detune_sign: -1,
                detune_semi: 0,
                detune_fine: 4,
                mod_mode: 0,
                mute_other: false,
                chip_pitch_mod: 0,
                vib_wave: 0,
                vib_delay: 30,
                vib_rate: 52,
                vib_depth: 6,
                raw_hw_codes: false,
            },
            CzPreset::SplitBassPluck => Self {
                line: [
                    CzLineSpec {
                        env: [
                            CzEnvSpec::stages(
                                [99, 86, 50, 50, 50, 50, 50, 50],
                                [24, 0, 0, 0, 0, 0, 0, 0],
                                None,
                                1,
                            ),
                            CzEnvSpec::stages(
                                [99, 74, 52, 62, 50, 50, 50, 50],
                                [99, 54, 24, 0, 0, 0, 0, 0],
                                Some(2),
                                3,
                            ),
                            CzEnvSpec::stages(
                                [99, 70, 54, 60, 50, 50, 50, 50],
                                [99, 86, 72, 0, 0, 0, 0, 0],
                                Some(2),
                                3,
                            ),
                        ],
                        wave: 1, // Square
                        second_wave: 0,
                        window: 0,
                        alternate: false,
                        dca_key: 3,
                        dcw_key: 2,
                    },
                    CzLineSpec {
                        env: [
                            CzEnvSpec::inactive(),
                            CzEnvSpec::stages(
                                [99, 72, 50, 60, 50, 50, 50, 50],
                                [96, 48, 20, 0, 0, 0, 0, 0],
                                Some(2),
                                3,
                            ),
                            CzEnvSpec::stages(
                                [99, 68, 58, 50, 50, 50, 50, 50],
                                [94, 78, 0, 0, 0, 0, 0, 0],
                                Some(1),
                                2,
                            ),
                        ],
                        wave: 2, // Narrow Pulse
                        second_wave: 0,
                        window: 0,
                        alternate: false,
                        dca_key: 3,
                        dcw_key: 2,
                    },
                ],
                mode: 3,
                octave: -1,
                detune_sign: 1,
                detune_semi: 0,
                detune_fine: 5,
                mod_mode: 0,
                mute_other: false,
                chip_pitch_mod: 0,
                vib_wave: 0,
                vib_delay: 0,
                vib_rate: 50,
                vib_depth: 0,
                raw_hw_codes: false,
            },
            CzPreset::StepArpWaveSeq => Self {
                line: [
                    CzLineSpec {
                        env: [
                            // 8-stage octave-hopping pitch sequence on DCO!
                            CzEnvSpec::stages(
                                [95, 66, 66, 66, 66, 66, 66, 58],
                                [0, 68, 0, 70, 0, 68, 0, 0],
                                Some(6),
                                7,
                            ),
                            // 8-stage rhythmic filter-gate sequence on DCW!
                            CzEnvSpec::stages(
                                [99, 66, 68, 66, 68, 66, 68, 54],
                                [99, 28, 92, 24, 86, 20, 78, 0],
                                Some(6),
                                7,
                            ),
                            CzEnvSpec::stages(
                                [98, 66, 68, 66, 68, 66, 68, 50],
                                [99, 76, 96, 74, 94, 72, 88, 0],
                                Some(6),
                                7,
                            ),
                        ],
                        wave: 6,
                        second_wave: 0,
                        window: 1, // Reso 1 (Sawtooth window)
                        alternate: true,
                        dca_key: 1,
                        dcw_key: 1,
                    },
                    CzLineSpec::new(),
                ],
                mode: 2, // 1 + 1'
                octave: 0,
                detune_sign: 1,
                detune_semi: 0,
                detune_fine: 9,
                mod_mode: 0,
                mute_other: false,
                chip_pitch_mod: 0,
                vib_wave: 0,
                vib_delay: 40,
                vib_rate: 58,
                vib_depth: 10,
                raw_hw_codes: false,
            },
            CzPreset::CosmicNoiseChime => Self {
                line: [
                    CzLineSpec {
                        env: [
                            CzEnvSpec::inactive(),
                            CzEnvSpec::stages(
                                [96, 62, 54, 48, 44, 40, 50, 50],
                                [96, 52, 78, 40, 26, 0, 0, 0],
                                Some(4),
                                5,
                            ),
                            CzEnvSpec::stages(
                                [96, 64, 52, 46, 40, 50, 50, 50],
                                [99, 80, 68, 44, 0, 0, 0, 0],
                                Some(3),
                                4,
                            ),
                        ],
                        wave: 0,
                        second_wave: 6,
                        window: 3, // Reso 3
                        alternate: true,
                        dca_key: 2,
                        dcw_key: 2,
                    },
                    CzLineSpec {
                        env: [
                            CzEnvSpec::inactive(),
                            CzEnvSpec::stages(
                                [98, 68, 56, 44, 50, 50, 50, 50],
                                [92, 48, 22, 0, 0, 0, 0, 0],
                                Some(2),
                                3,
                            ),
                            CzEnvSpec::stages(
                                [98, 72, 54, 42, 50, 50, 50, 50],
                                [90, 58, 30, 0, 0, 0, 0, 0],
                                Some(2),
                                3,
                            ),
                        ],
                        wave: 1,
                        second_wave: 0,
                        window: 0,
                        alternate: false,
                        dca_key: 3,
                        dcw_key: 2,
                    },
                ],
                mode: 3,
                octave: 0,
                detune_sign: -1,
                detune_semi: 12,
                detune_fine: 8,
                mod_mode: 2, // Hardware 8-sample +32-semitone Noise Pitch Mod
                mute_other: false,
                chip_pitch_mod: 0,
                vib_wave: 0,
                vib_delay: 20,
                vib_rate: 62,
                vib_depth: 15,
                raw_hw_codes: false,
            },
        }
    }
}

/// Curated 8-stage Casio CZ factory-style presets available without external files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CzPreset {
    BrassEnsemble,
    ResoSweepBell,
    ElectricPiano8Stage,
    SplitBassPluck,
    StepArpWaveSeq,
    CosmicNoiseChime,
}

// ============================================================================
// Interrupt-Driven 8-Stage Envelope Controller (`Upd933IrqCallback`)
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CzEnvRun {
    pub step: u8,
    pub done: bool,
}

impl CzEnvRun {
    pub const DONE: Self = Self { step: 0, done: true };
}

/// `#![no_std]` 8-stage `DCO` / `DCW` / `DCA` envelope sequencer driven
/// directly by `Upd933IrqCallback::on_irq_service`.
///
/// Whenever a hardware envelope reaches a non-sustaining stage target, the
/// uPD933 asserts `RQ = 1` and invokes `on_irq_service`. This controller pulls
/// `CS` low (`0`), drains all asserted envelope status bytes via `read_byte()`,
/// advances each interrupted `(voice, env_kind)` stage, writes the next 3-byte
/// `[reg, msb, lsb]` segment word, and raises `CS` high (`1`) so the chip
/// automatically arms its countdown timer to the next earliest stage boundary.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CzEnvController {
    pub tone: CzTonePatch,
    pub runs: [[CzEnvRun; 3]; VOICE_COUNT],
    /// Maps each uPD933 voice (`0..8`) to `0` (`line[0]`), `1` (`line[1]`), or `0xff` (unused).
    pub voice_line: [u8; VOICE_COUNT],
    /// Per-voice linear amplitude weight in `Q8` (`0..=256`, where `256` = unity `0 dB`).
    pub voice_gain_q8: [u16; VOICE_COUNT],
    /// Global DCW depth multiplier in `Q8` (`256` = `1.0x`, up to `384` = `1.5x`).
    pub dcw_scale_q8: u16,
    /// Per-envelope-kind signed rate trim (`-64..=+64` hardware rate steps).
    pub rate_trim: [i8; 3],
    /// Signed semitone offset from middle C (`C4 = MIDI 60`) for `dca_key` / `dcw_key`.
    pub semitones_above_c4: f32,
    pub gate_high: bool,
    pub irq_edges: u32,
    pub irq_serviced_steps: u32,
}

impl Default for CzEnvController {
    #[inline]
    fn default() -> Self {
        Self::new(CzTonePatch::default())
    }
}

impl CzEnvController {
    pub const fn new(tone: CzTonePatch) -> Self {
        Self {
            tone,
            runs: [[CzEnvRun::DONE; 3]; VOICE_COUNT],
            voice_line: [0xff; VOICE_COUNT],
            voice_gain_q8: [256; VOICE_COUNT],
            dcw_scale_q8: 256,
            rate_trim: [0; 3],
            semitones_above_c4: 0.0,
            gate_high: false,
            irq_edges: 0,
            irq_serviced_steps: 0,
        }
    }

    pub fn reset(&mut self) {
        self.runs = [[CzEnvRun::DONE; 3]; VOICE_COUNT];
        self.gate_high = false;
        self.irq_edges = 0;
        self.irq_serviced_steps = 0;
    }

    /// Assigns hardware voice `vnum` (`0..8`) to `line_idx` (`0` or `1`) with
    /// `Q8` linear gain (`256` = unity, `0` = silent).
    #[inline]
    pub fn bind_voice(&mut self, vnum: usize, line_idx: Option<usize>, gain_q8: u16) {
        if vnum < VOICE_COUNT {
            self.voice_line[vnum] = match line_idx {
                Some(l) if l < 2 => l as u8,
                _ => 0xff,
            };
            self.voice_gain_q8[vnum] = gain_q8;
        }
    }

    /// Triggers Step 0 across all bound voices (`DCO`, `DCW`, `DCA`) over the
    /// uPD933 `CS`-framed serial bus. If `hard_reset` is true, zeroes phase and
    /// envelope accumulators; if false (legato ratchet), keeps current `DCA`
    /// accumulator continuous while restarting Step 0 contours.
    pub fn note_on(&mut self, chip: &mut Upd933Core, hard_reset: bool) {
        self.gate_high = true;
        chip.cs_set_line(0);
        let mut v = 0usize;
        while v < VOICE_COUNT {
            let l = self.voice_line[v] as usize;
            if l < 2 {
                if hard_reset {
                    Self::send_serial(chip, 0x98 + (v as u8), 0);
                    chip.dca[v].current = 0;
                    chip.dcw[v].current = 0;
                    chip.dco[v].current = 0;
                    chip.update_pitch_step(v);
                }
                let mut e = 0usize;
                while e < 3 {
                    self.runs[v][e] = CzEnvRun {
                        step: 0,
                        done: false,
                    };
                    self.write_segment_cs_low(chip, v, l, e, 0);
                    e += 1;
                }
            } else {
                self.runs[v] = [CzEnvRun::DONE; 3];
            }
            v += 1;
        }
        chip.cs_set_line(1);
    }

    /// Releases all bound voices: any envelope holding at or before its `sustain`
    /// stage jumps immediately to `min(end, sustain + 1)` and arms the hardware
    /// `RQ` timer for any remaining post-sustain release stages (`sustain + 1 ..= end`).
    pub fn note_off(&mut self, chip: &mut Upd933Core) {
        if !self.gate_high {
            return;
        }
        self.gate_high = false;
        chip.cs_set_line(0);
        let mut v = 0usize;
        while v < VOICE_COUNT {
            let l = self.voice_line[v] as usize;
            if l < 2 {
                let mut e = 0usize;
                while e < 3 {
                    if !self.runs[v][e].done {
                        let env = &self.tone.line[l].env[e];
                        if let Some(sus) = env.sustain_step() {
                            if self.runs[v][e].step <= sus {
                                let next = if sus < env.end { sus + 1 } else { env.end };
                                self.runs[v][e].step = next;
                                self.write_segment_cs_low(chip, v, l, e, next);
                            }
                        }
                    }
                    e += 1;
                }
            }
            v += 1;
        }
        chip.cs_set_line(1);
    }

    /// Retargets active envelope stages in place (without resetting oscillator
    /// phase or current envelope accumulators) when live macro parameters move.
    pub fn refresh_active_segments(&mut self, chip: &mut Upd933Core) {
        chip.cs_set_line(0);
        let mut v = 0usize;
        while v < VOICE_COUNT {
            let l = self.voice_line[v] as usize;
            if l < 2 {
                let mut e = 0usize;
                while e < 3 {
                    if !self.runs[v][e].done {
                        let end = self.tone.line[l].env[e].end.min(7);
                        if self.runs[v][e].step > end {
                            self.runs[v][e].step = end;
                        }
                        let step = self.runs[v][e].step;
                        self.write_segment_cs_low(chip, v, l, e, step);
                    }
                    e += 1;
                }
            }
            v += 1;
        }
        chip.cs_set_line(1);
    }

    /// Returns true if any bound voice's `DCA` envelope is still running or non-zero.
    #[inline]
    pub fn is_sounding(&self, chip: &Upd933Core) -> bool {
        if self.gate_high {
            return true;
        }
        let mut v = 0usize;
        while v < VOICE_COUNT {
            if self.voice_line[v] < 2 && (!self.runs[v][2].done || chip.dca[v].current != 0) {
                return true;
            }
            v += 1;
        }
        false
    }

    #[inline]
    fn send_serial(chip: &mut Upd933Core, reg: u8, value: u16) {
        chip.write_byte(reg);
        chip.write_byte((value >> 8) as u8);
        chip.write_byte((value & 0xff) as u8);
    }

    fn compute_segment_word(
        &self,
        chip: &Upd933Core,
        vnum: usize,
        line_idx: usize,
        env_idx: usize,
        step: u8,
    ) -> (u16, bool) {
        let line = &self.tone.line[line_idx];
        let env = &line.env[env_idx];
        let end = env.end.min(7);
        let s = step.min(end) as usize;
        let kind = match env_idx {
            0 => Upd933IrqEnv::Dco,
            1 => Upd933IrqEnv::Dcw,
            _ => Upd933IrqEnv::Dca,
        };

        // 1. Compute 7-bit hardware target level
        let mut hw_level: u8 = if step >= end {
            0
        } else if self.tone.raw_hw_codes {
            env.level[s] & 0x7f
        } else {
            cz_level_to_hw(kind, env.level[s])
        };

        // Apply DCW depth macro & key-follow (`dcw_key` 0..=9)
        if env_idx == 1 && hw_level > 0 {
            let mut scaled = (u32::from(hw_level) * u32::from(self.dcw_scale_q8) + 128) >> 8;
            if line.dcw_key > 0 && self.semitones_above_c4 > 0.0 {
                let kf = fast_exp2_f32(-(line.dcw_key as f32) * self.semitones_above_c4 / 72.0);
                scaled = ((scaled as f32) * kf + 0.5) as u32;
            }
            hw_level = if scaled > 127 { 127 } else { scaled as u8 };
        }

        // Apply per-voice velocity/mix gain to DCA stages (`0..=256` Q8 linear -> dB offset)
        if env_idx == 2 && hw_level > 0 {
            let gain_q8 = self.voice_gain_q8[vnum];
            if gain_q8 == 0 {
                hw_level = 0;
            } else if gain_q8 < 256 {
                let full_lvl = linear_to_dca_level((gain_q8 as f32) * (1.0 / 256.0));
                let attenuation = 127u8.saturating_sub(full_lvl);
                // Do not rescale panel or imported chip levels: one mapping only.
                hw_level = hw_level.saturating_sub(attenuation);
            }
        }

        // 2. Compute 7-bit hardware rate with key-follow (`dca_key` 0..=9) and live rate trim
        let base_rate = if self.tone.raw_hw_codes {
            env.rate[s] & 0x7f
        } else {
            cz_rate_to_hw(kind, env.rate[s])
        };
        let trimmed = (i32::from(base_rate) + i32::from(self.rate_trim[env_idx])).clamp(0, 127) as u8;
        let hw_rate = if env_idx == 2 && line.dca_key > 0 && self.semitones_above_c4 > 0.0 {
            let speed = fast_exp2_f32((line.dca_key as f32) * self.semitones_above_c4 / 72.0);
            let wanted = ((env_rate(trimmed) as f32) * speed + 0.5) as u32;
            rate_code_for_step(wanted)
        } else {
            trimmed
        };

        // 3. Compare exact 32-bit target against chip's live `current` accumulator!
        let (cur, shift, is_pitch) = match env_idx {
            0 => (chip.dco[vnum].current, DCO_TARGET_SHIFT, true),
            1 => (chip.dcw[vnum].current, DCW_TARGET_SHIFT, false),
            _ => (chip.dca[vnum].current, DCA_TARGET_SHIFT, false),
        };
        let target = env_target(u16::from(hw_level), shift, is_pitch);
        let down = cur > target;

        // Sustain bit (`0x0080`):
        // - Set on `sustain` stage while `gate_high` so hardware holds without IRQ.
        // - On `end` stage (`target == 0`): if `cur == 0` already, set `sustain = 1`
        //   and mark `already_done = true`; otherwise leave `sustain = 0` so the
        //   uPD933 fires one final completion IRQ when `current` reaches `0`!
        let is_sustain_hold = self.gate_high && env.sustain_step() == Some(step) && step < end;
        let already_at_end_zero = step >= end && cur == target;
        let sustain_bit = if is_sustain_hold || already_at_end_zero {
            0x0080u16
        } else {
            0
        };

        let word = (if down { 0x8000u16 } else { 0 })
            | (u16::from(hw_rate) << 8)
            | sustain_bit
            | u16::from(hw_level & 0x7f);

        (word, already_at_end_zero)
    }

    fn write_segment_cs_low(
        &mut self,
        chip: &mut Upd933Core,
        vnum: usize,
        line_idx: usize,
        env_idx: usize,
        step: u8,
    ) {
        let (word, already_done) = self.compute_segment_word(chip, vnum, line_idx, env_idx, step);
        let reg_base: u8 = match env_idx {
            0 => 0x10,
            1 => 0x20,
            _ => 0x00,
        };
        Self::send_serial(chip, reg_base + (vnum as u8), word);
        if already_done {
            self.runs[vnum][env_idx].done = true;
        }
    }
}

impl Upd933IrqCallback for CzEnvController {
    #[inline]
    fn on_irq_change(&mut self, state: u8) {
        if state != 0 {
            self.irq_edges = self.irq_edges.wrapping_add(1);
        }
    }

    fn on_irq_service(&mut self, chip: &mut Upd933Core) {
        chip.cs_set_line(0);
        // Drain up to all 24 hardware envelope IRQ sources per sample
        let mut guard = 0usize;
        while guard < 32 {
            let status = chip.read_byte();
            let (kind, vnum) = match decode_irq_status(status) {
                Some(pair) => pair,
                None => break,
            };
            self.irq_serviced_steps = self.irq_serviced_steps.wrapping_add(1);
            let env_idx = kind as usize;
            let l = self.voice_line[vnum] as usize;
            if l < 2 && !self.runs[vnum][env_idx].done {
                let env = &self.tone.line[l].env[env_idx];
                let end = env.end.min(7);
                let cur_step = self.runs[vnum][env_idx].step;
                if cur_step >= end {
                    // Final stage reached target 0 (`Upd933Env::update` already latched `sustain = 1`)
                    self.runs[vnum][env_idx].done = true;
                } else if self.gate_high && env.sustain_step() == Some(cur_step) {
                    // Defensive hold if sustain was reached
                } else {
                    let next_step = cur_step + 1;
                    self.runs[vnum][env_idx].step = next_step;
                    self.write_segment_cs_low(chip, vnum, l, env_idx, next_step);
                }
            }
            guard += 1;
        }
        chip.cs_set_line(1);
    }
}

// ============================================================================
// Leviathan CZPD 8-Stage Interrupt-Driven Chip Voice (`CzChipVoice`)
// ============================================================================

#[inline]
fn param_choice_8(x: f32) -> usize {
    let c = clamp01(x);
    let idx = (c * 8.0) as usize;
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

/// Synthesizes a multi-segment `CzTonePatch` from Leviathan's 8 `CZPD` macro
/// parameters when no explicit custom/SysEx `CzTonePatch` is loaded on the lane.
fn build_macro_multi_stage_tone(params: &[f32; 8]) -> CzTonePatch {
    let [wave_a, wave_b_mix, depth, dcw_decay, amp_attack, amp_release, _mod_mode, _detune] =
        *params;
    let (hw_wave_a, hw_win_a) = czpd_wave_and_window(param_choice_8(wave_a));
    let b_scan = if 2.0 * wave_b_mix - 1.0 > 0.0 {
        2.0 * wave_b_mix - 1.0
    } else {
        0.0
    };
    let (hw_wave_b, hw_win_b) = czpd_wave_and_window(param_choice_8(b_scan));

    let attack_s = 0.001 + 0.15 * amp_attack * amp_attack;
    let release_s = 0.006 + 1.5 * amp_release * amp_release;
    let dcw_decay_s = 0.012 + 1.2 * dcw_decay * dcw_decay;

    let d = clamp01(depth);
    let peak_dcw = (d * 127.0 + 0.5) as u8;
    let knee_dcw = (d * 0.52 * 127.0 + 0.5) as u8;
    let floor_dcw = (d * 0.20 * 127.0 + 0.5) as u8;

    let full_dca_delta = env_target(127, DCA_TARGET_SHIFT, false);
    let atk_r = rate_code_for_delta(full_dca_delta, attack_s);
    let body_r = rate_code_for_delta(full_dca_delta / 8, attack_s * 1.5 + 0.015);
    let rel1_r = rate_code_for_delta(full_dca_delta / 2, release_s * 0.55);
    let rel2_r = rate_code_for_delta(full_dca_delta / 2, release_s * 0.75);

    let full_dcw_delta = env_target(u16::from(peak_dcw.max(1)), DCW_TARGET_SHIFT, false);
    let dcw_snap_r = 127u8; // 1.7 ms hardware snap to peak harmonic bite
    let dcw_fast_r = rate_code_for_delta(full_dcw_delta / 2, dcw_decay_s * 0.55);
    let dcw_slow_r = rate_code_for_delta(full_dcw_delta / 2, dcw_decay_s * 1.45);
    let dcw_rel_r = rate_code_for_delta(full_dcw_delta / 4, release_s);

    // 4-stage dual-slope DCW envelope:
    // Step 0: Snap to `peak_dcw` -> IRQ -> Step 1: Fast punch to `knee_dcw` -> IRQ ->
    // Step 2 (SUS): Slow body decay to `floor_dcw` -> Note-Off -> Step 3 (END): Release to `0`!
    let dcw_env = CzEnvSpec::stages(
        [dcw_snap_r, dcw_fast_r, dcw_slow_r, dcw_rel_r, 64, 64, 64, 64],
        [peak_dcw, knee_dcw, floor_dcw, 0, 0, 0, 0, 0],
        Some(2),
        3,
    );

    // 4-stage multi-slope DCA envelope:
    // Step 0: Attack to 127 -> IRQ -> Step 1 (SUS): Slight natural settle 124 ->
    // Note-Off -> Step 2: Fast initial release 48 -> IRQ -> Step 3 (END): Smooth tail to 0!
    let dca_env = CzEnvSpec::stages(
        [atk_r, body_r, rel1_r, rel2_r, 64, 64, 64, 64],
        [127, 124, 48, 0, 0, 0, 0, 0],
        Some(1),
        3,
    );

    let line_a = CzLineSpec {
        env: [CzEnvSpec::inactive(), dcw_env, dca_env],
        wave: hw_wave_a,
        second_wave: hw_wave_a,
        window: hw_win_a,
        alternate: false,
        dca_key: 0,
        dcw_key: 0,
    };
    let line_b = CzLineSpec {
        env: [CzEnvSpec::inactive(), dcw_env, dca_env],
        wave: hw_wave_b,
        second_wave: hw_wave_b,
        window: hw_win_b,
        alternate: false,
        dca_key: 0,
        dcw_key: 0,
    };

    CzTonePatch {
        line: [line_a, line_b],
        mode: 3,
        octave: 0,
        detune_sign: 1,
        detune_semi: 0,
        detune_fine: 0,
        mod_mode: 0,
        mute_other: false,
        chip_pitch_mod: 0,
        vib_wave: 0,
        vib_delay: 0,
        vib_rate: 50,
        vib_depth: 0,
        raw_hw_codes: true,
    }
}

/// Complete interrupt-driven `CZPD` chip-mode voice combining `Upd933Core`,
/// 8-stage `CzEnvController` (`Upd933IrqCallback`), delayed LFO vibrato,
/// optional custom/SysEx `CzTonePatch`, and 16-tap `40 kHz` sinc reconstruction.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CzChipVoice {
    pub chip: Upd933Core,
    pub env_ctrl: CzEnvController,
    resampler: CzSincResampler,
    custom_tone: Option<CzTonePatch>,
    velocity: f32,
    vib_phase: f32,
    note_age_samples: u32,
    ctrl_divider: u8,
    has_custom: u8,
    active_latch: u8,
    last_gains_q8: [u16; 6],
}

const _: () = assert!(core::mem::size_of::<CzChipVoice>() <= 1280);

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
            env_ctrl: CzEnvController::new(CzTonePatch::preset(CzPreset::BrassEnsemble)),
            resampler: CzSincResampler::NEW,
            custom_tone: None,
            velocity: 0.0,
            vib_phase: 0.0,
            note_age_samples: 0,
            ctrl_divider: 0,
            has_custom: 0,
            active_latch: 0,
            last_gains_q8: [0; 6],
        }
    }

    pub fn reset(&mut self) {
        let saved_tone = self.custom_tone;
        self.chip.reset();
        self.env_ctrl.reset();
        self.resampler.reset();
        self.custom_tone = saved_tone;
        self.velocity = 0.0;
        self.vib_phase = 0.0;
        self.note_age_samples = 0;
        self.ctrl_divider = 0;
        self.active_latch = 0;
        self.last_gains_q8 = [0; 6];
    }

    /// Loads or clears a full 8-stage Casio CZ `CzTonePatch` (e.g. from SysEx or
    /// `CzTonePatch::preset(...)`). Passing `None` restores macro-synthesized
    /// multi-segment `CZPD` mode.
    pub fn set_custom_tone(&mut self, tone: Option<CzTonePatch>) {
        if self.custom_tone != tone {
            self.custom_tone = tone;
            self.has_custom = u8::from(tone.is_some());
            self.chip.reset();
            self.env_ctrl.reset();
            self.resampler.reset();
            self.active_latch = 0;
        }
    }

    #[inline]
    pub const fn custom_tone(&self) -> Option<CzTonePatch> {
        self.custom_tone
    }

    fn write_config(&mut self, reg: u8, value: u16) {
        if self.chip.read_reg_shadow(reg) != value { self.chip.write_reg(reg, value); }
    }

    fn compute_vibrato_semitones(&mut self, tone: &CzTonePatch, advance_lfo: bool) -> f32 {
        if tone.vib_depth == 0 {
            return 0.0;
        }
        let delay_samples = if tone.vib_delay == 0 {
            0u32
        } else {
            (0.01 * fast_exp2_f32((tone.vib_delay as f32) * 0.1) * 40_000.0) as u32
        };
        if self.note_age_samples < delay_samples {
            return 0.0;
        }
        if advance_lfo {
            let lfo_hz = 0.1 * fast_exp2_f32((tone.vib_rate as f32) / 13.0);
            self.vib_phase += (CONTROL_TICK_SAMPLES as f32 / 40_000.0) * lfo_hz;
            if self.vib_phase >= 1.0 {
                self.vib_phase -= (self.vib_phase as u32) as f32;
            }
        }
        let x = self.vib_phase;
        let wave = match tone.vib_wave & 3 {
            0 => 1.0 - 4.0 * abs_f32(x - 0.5),
            1 => 2.0 * x - 1.0,
            2 => 1.0 - 2.0 * x,
            _ => {
                if x < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
        };
        wave * ((tone.vib_depth as f32) / 99.0) * 1.5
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
        let [_wave_a, wave_b_mix, depth, dcw_decay, amp_attack, amp_release, mod_mode, detune] =
            *params;

        // C4 = 261.62558 Hz -> semitones_above_c4 for key-follow
        let semi_c4 = if base_hz > 1.0 {
            12.0 * (super::upd933::fast_log2_f32(base_hz) - 8.031_359_7)
        } else {
            0.0
        };
        self.env_ctrl.semitones_above_c4 = semi_c4;

        if let Some(tone) = self.custom_tone {
            self.step_custom_tone(
                tone,
                base_hz,
                sample_rate,
                gate,
                trigger,
                depth,
                dcw_decay,
                amp_attack,
                amp_release,
                mod_mode,
                detune,
                rng,
                calibrated,
            )
        } else {
            self.step_macro_czpd(
                base_hz,
                sample_rate,
                gate,
                trigger,
                params,
                wave_b_mix,
                mod_mode,
                detune,
                rng,
                calibrated,
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step_custom_tone(
        &mut self,
        tone: CzTonePatch,
        base_hz: f32,
        sample_rate: f32,
        gate: bool,
        trigger: Option<f32>,
        depth: f32,
        dcw_decay: f32,
        amp_attack: f32,
        amp_release: f32,
        mod_mode: f32,
        detune: f32,
        rng: &mut u32,
        calibrated: bool,
    ) -> f32 {
        self.env_ctrl.tone = tone;
        // Explicit tones use their own envelopes, vibrato and modulation.
        // Legacy CZPD macro values must not silently override imported tones.
        let _ = (depth, dcw_decay, amp_attack, amp_release, mod_mode, detune);
        self.env_ctrl.dcw_scale_q8 = 256;
        self.env_ctrl.rate_trim = [0; 3];

        if let Some(vel) = trigger {
            let was_silent = !self.env_ctrl.is_sounding(&self.chip);
            self.velocity = clamp01(vel);
            self.note_age_samples = 0;
            self.vib_phase = 0.0;
            if was_silent {
                *rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                self.chip
                    .set_seed(0x0000_0933_0000_0000 | u64::from(*rng));
            }
            let vel_q8 = (self.velocity * 256.0 + 0.5) as u16;
            for v in 0..VOICE_COUNT {
                self.env_ctrl.bind_voice(v, None, 0);
            }
            match tone.mode & 3 {
                0 => self.env_ctrl.bind_voice(5, Some(0), vel_q8),
                1 => self.env_ctrl.bind_voice(5, Some(1), vel_q8),
                2 => {
                    self.env_ctrl.bind_voice(5, Some(0), vel_q8);
                    self.env_ctrl.bind_voice(0, Some(0), vel_q8);
                }
                _ => {
                    self.env_ctrl.bind_voice(5, Some(0), vel_q8);
                    self.env_ctrl.bind_voice(0, Some(1), vel_q8);
                }
            }
            self.env_ctrl.note_on(&mut self.chip, was_silent);
            self.active_latch = 1;
        } else if !gate && self.env_ctrl.gate_high {
            self.env_ctrl.note_off(&mut self.chip);
        }

        if self.active_latch == 0 && !gate {
            return 0.0;
        }

        // Configure oscillator waveforms, modulation bits & detune/vibrato pitch
        let line0_idx = if (tone.mode & 3) == 1 { 1 } else { 0 };
        let line1_idx = if (tone.mode & 3) == 2 { 0 } else { 1 };
        let w_a = tone.line[line0_idx].wave_register_word();
        let w_b = tone.line[line1_idx].wave_register_word();

        let eff_mod = tone.mod_mode;
        let mut mod_bits: u16 = match eff_mod {
            1 => 0x0020, // ring_mod
            2 => 0x0018, // pitch_mod = 3 (noise)
            _ => 0,
        };
        if tone.chip_pitch_mod != 0 {
            mod_bits = (mod_bits & 0x0020) | (u16::from(tone.chip_pitch_mod & 3) << 3);
        }
        if tone.mute_other {
            mod_bits |= 0x0004;
        }

        self.write_config(0x6d, w_a); // voice 5 wave
        self.write_config(0x68, w_b); // voice 0 wave
        self.write_config(mod_reg_for_even_voice(0), mod_bits); // reg 0x6a -> voice 0 mod

        let vib_semi = self.compute_vibrato_semitones(&tone, false);
        let oct_mult = match tone.octave {
            o if o < 0 => 0.5_f32,
            o if o > 0 => 2.0_f32,
            _ => 1.0_f32,
        };
        let patch_detune_semi = (tone.detune_sign as f32)
            * ((tone.detune_semi as f32) + (tone.detune_fine as f32) / 60.0);
        let extra_semi = 0.0;

        let hz_a = base_hz * oct_mult * fast_exp2_f32(vib_semi / 12.0);
        let hz_b =
            base_hz * oct_mult * fast_exp2_f32((vib_semi + patch_detune_semi + extra_semi) / 12.0);

        let pa = hz_to_pitch_reg(hz_a);
        let pb = hz_to_pitch_reg(hz_b);
        if self.chip.voices[5].pitch != pa {
            self.chip.write_reg(0x65, pa);
        }
        if self.chip.voices[0].pitch != pb {
            self.chip.write_reg(0x60, pb);
        }

        if !self.env_ctrl.is_sounding(&self.chip) && self.resampler.history_empty() {
            self.resampler.reset();
            self.active_latch = 0;
            return 0.0;
        }

        let chip_ref = &mut self.chip;
        let ctrl_ref = &mut self.env_ctrl;
        let age_ref = &mut self.note_age_samples;
        let div_ref = &mut self.ctrl_divider;
        let vib_phase_ref = &mut self.vib_phase;

        let out = self.resampler.step(sample_rate, || {
            *age_ref = age_ref.wrapping_add(1);
            *div_ref = div_ref.wrapping_add(1);
            if *div_ref >= CONTROL_TICK_SAMPLES {
                *div_ref = 0;
                if tone.vib_depth > 0 {
                    let lfo_hz = 0.1 * fast_exp2_f32((tone.vib_rate as f32) / 13.0);
                    *vib_phase_ref += (CONTROL_TICK_SAMPLES as f32 / 40_000.0) * lfo_hz;
                    if *vib_phase_ref >= 1.0 {
                        *vib_phase_ref -= (*vib_phase_ref as u32) as f32;
                    }
                }
            }
            chip_ref.tick_sample_with_irq(ctrl_ref)
        });

        out * if calibrated { 0.76 } else { 1.0 }
    }

    #[allow(clippy::too_many_arguments)]
    fn step_macro_czpd(
        &mut self,
        base_hz: f32,
        sample_rate: f32,
        gate: bool,
        trigger: Option<f32>,
        params: &[f32; 8],
        wave_b_mix: f32,
        mod_mode: f32,
        detune: f32,
        rng: &mut u32,
        calibrated: bool,
    ) -> f32 {
        let tone = build_macro_multi_stage_tone(params);
        self.env_ctrl.tone = tone;
        self.env_ctrl.dcw_scale_q8 = 256;
        self.env_ctrl.rate_trim = [0; 3];

        let blend = if wave_b_mix < 0.5 { wave_b_mix } else { 0.5 };
        let m = clamp01(mod_mode);
        let (dry_w, ring_w, noise_w) = if m <= 0.5 {
            let r = 2.0 * m;
            (1.0 - r, r, 0.0)
        } else {
            let n = 2.0 * m - 1.0;
            (0.0, 1.0 - n, n)
        };

        if let Some(vel) = trigger {
            let was_silent = !self.env_ctrl.is_sounding(&self.chip);
            self.velocity = clamp01(vel);
            if was_silent {
                *rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                self.chip
                    .set_seed(0x0000_0933_0000_0000 | u64::from(*rng));
            }
        }

        if self.active_latch == 0 && trigger.is_none() && !gate {
            return 0.0;
        }

        let v = self.velocity;
        let g_dry_a = (v * dry_w * (1.0 - blend) * 256.0 + 0.5) as u16;
        let g_dry_b = (v * dry_w * blend * 256.0 + 0.5) as u16;
        let g_ring = (v * ring_w * 256.0 + 0.5) as u16;
        let g_noise = (v * noise_w * 256.0 + 0.5) as u16;
        let gains: [u16; 6] = [
            g_dry_a,
            g_dry_b,
            if g_ring > 0 { 256 } else { 0 },
            g_ring,
            if g_noise > 0 { 256 } else { 0 },
            g_noise,
        ];

        // Configure 3 hardware pairs: (5,0) clean, (7,2) ring+mute, (1,4) noise+ring+mute
        let w_a = tone.line[0].wave_register_word();
        let w_b = tone.line[1].wave_register_word();
        self.write_config(0x6d, w_a);
        self.write_config(0x6f, w_a);
        self.write_config(0x69, w_a);
        self.write_config(0x68, w_b);
        self.write_config(0x6a, w_b);
        self.write_config(0x6c, w_b | 0x0024);
        self.write_config(0x6e, 0x003c);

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
        let pa = hz_to_pitch_reg(hz_a);
        let pb = hz_to_pitch_reg(hz_b);
        for &(vo, ve) in &[(5usize, 0usize), (7, 2), (1, 4)] {
            if self.chip.voices[vo].pitch != pa {
                self.chip.write_reg(0x60 + (vo as u8), pa);
            }
            if self.chip.voices[ve].pitch != pb {
                self.chip.write_reg(0x60 + (ve as u8), pb);
            }
        }

        let bind_pairs = [
            (5usize, 0usize, gains[0]),
            (0, 1, gains[1]),
            (7, 0, gains[2]),
            (2, 1, gains[3]),
            (1, 0, gains[4]),
            (4, 1, gains[5]),
        ];
        for v_unused in [3usize, 6] {
            self.env_ctrl.bind_voice(v_unused, None, 0);
        }
        for &(vn, ln, g) in &bind_pairs {
            self.env_ctrl.bind_voice(vn, Some(ln), g);
        }

        if trigger.is_some() {
            let was_silent = self.active_latch == 0 || !self.env_ctrl.is_sounding(&self.chip);
            // Snap silent dry-canceled odd carriers 7 & 1 directly to full carrier amplitude
            self.env_ctrl.note_on(&mut self.chip, was_silent);
            for &(carrier_v, active_g) in &[(7usize, gains[2]), (1usize, gains[4])] {
                let cur = if active_g > 0 {
                    env_target(127, DCA_TARGET_SHIFT, false)
                } else {
                    0
                };
                self.chip.dca[carrier_v].current = cur;
                self.chip.dca[carrier_v].target = cur;
                self.chip.dca[carrier_v].sustain = 1;
                self.chip.dca[carrier_v].irq = 0;
                self.env_ctrl.runs[carrier_v][2] = CzEnvRun::DONE;
            }
            self.last_gains_q8 = gains;
            self.active_latch = 1;
        } else if !gate && self.env_ctrl.gate_high {
            // Keep carriers 7 & 1 alive while their muted even partners 2 & 4 release!
            self.env_ctrl.runs[7][2] = CzEnvRun::DONE;
            self.env_ctrl.runs[1][2] = CzEnvRun::DONE;
            self.env_ctrl.note_off(&mut self.chip);
        } else if gate && self.last_gains_q8 != gains {
            self.env_ctrl.refresh_active_segments(&mut self.chip);
            self.last_gains_q8 = gains;
        }

        let audible_sounding = gate
            || !self.env_ctrl.runs[5][2].done
            || !self.env_ctrl.runs[0][2].done
            || !self.env_ctrl.runs[2][2].done
            || !self.env_ctrl.runs[4][2].done
            || self.chip.dca[5].current != 0
            || self.chip.dca[0].current != 0
            || self.chip.dca[2].current != 0
            || self.chip.dca[4].current != 0;

        if !audible_sounding {
            self.chip.dca[7].current = 0;
            self.chip.dca[7].target = 0;
            self.chip.dca[1].current = 0;
            self.chip.dca[1].target = 0;
            if self.resampler.history_empty() {
                self.resampler.reset();
                self.active_latch = 0;
                return 0.0;
            }
        }

        let chip_ref = &mut self.chip;
        let ctrl_ref = &mut self.env_ctrl;
        let out = self
            .resampler
            .step(sample_rate, || chip_ref.tick_sample_with_irq(ctrl_ref));
        out * if calibrated { 0.76 } else { 1.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eight_stage_envelope_advances_all_segments_exclusively_via_irq_callback() {
        let mut chip = Upd933Core::default();
        let mut tone = CzTonePatch::preset(CzPreset::StepArpWaveSeq);
        // Configure fast 8-stage DCO, DCW, DCA envelopes on Line 0 with sustain at stage 5, end at stage 7
        tone.mode = 0;
        tone.line[0].env[0] = CzEnvSpec::stages(
            [92, 90, 90, 90, 90, 90, 90, 88],
            [18, 4, 24, 8, 30, 12, 6, 0],
            Some(5),
            7,
        );
        tone.line[0].env[1] = CzEnvSpec::stages(
            [96, 88, 88, 88, 88, 88, 88, 84],
            [99, 30, 90, 25, 82, 50, 28, 0],
            Some(5),
            7,
        );
        tone.line[0].env[2] = CzEnvSpec::stages(
            [98, 86, 86, 86, 86, 86, 84, 80],
            [99, 70, 95, 68, 92, 78, 42, 0],
            Some(5),
            7,
        );

        let mut ctrl = CzEnvController::new(tone);
        ctrl.bind_voice(5, Some(0), 256);
        chip.write_reg(0x65, hz_to_pitch_reg(220.0));
        chip.write_reg(0x6d, tone.line[0].wave_register_word());

        ctrl.note_on(&mut chip, true);
        let mut seen_dca_steps = [false; MAX_CZ_STAGES];
        seen_dca_steps[ctrl.runs[5][2].step as usize] = true;

        // Hold gate long enough for steps 0 -> 1 -> 2 -> 3 -> 4 -> 5(SUS) to fire via RQ!
        for _ in 0..100_000 {
            chip.tick_sample_with_irq(&mut ctrl);
            seen_dca_steps[ctrl.runs[5][2].step as usize] = true;
        }

        // All three envelopes must now be holding cleanly at sustain stage 5!
        assert_eq!(ctrl.runs[5][0].step, 5);
        assert_eq!(ctrl.runs[5][1].step, 5);
        assert_eq!(ctrl.runs[5][2].step, 5);
        assert!(!ctrl.runs[5][2].done);
        for s in 0..=5 {
            assert!(seen_dca_steps[s], "missed pre-sustain stage {s}");
        }
        assert!(!seen_dca_steps[6], "crossed sustain while gate was still high");

        // Release gate -> jumps to stage 6, then RQ advances 6 -> 7(END) -> done!
        ctrl.note_off(&mut chip);
        assert_eq!(ctrl.runs[5][2].step, 6);
        seen_dca_steps[ctrl.runs[5][2].step as usize] = true;

        for _ in 0..100_000 {
            chip.tick_sample_with_irq(&mut ctrl);
            seen_dca_steps[ctrl.runs[5][2].step as usize] = true;
        }

        for s in 0..MAX_CZ_STAGES {
            assert!(seen_dca_steps[s], "missed stage {s}");
        }
        assert!(ctrl.runs[5][0].done);
        assert!(ctrl.runs[5][1].done);
        assert!(ctrl.runs[5][2].done);
        assert_eq!(chip.dca[5].current, 0);
        assert!(!ctrl.is_sounding(&chip));
        // 5 pre-sustain IRQ transitions + 2 post-sustain IRQ transitions (6->7 and 7->done) * 3 envs = 21!
        assert!(ctrl.irq_serviced_steps >= 21, "serviced={}", ctrl.irq_serviced_steps);
    }

    #[test]
    fn zero_delta_intermediate_steps_advance_without_stalling() {
        let mut chip = Upd933Core::default();
        let mut tone = CzTonePatch::default();
        tone.mode = 0;
        // Consecutive identical levels 80 -> 80 -> 80 before sustain at step 3!
        tone.line[0].env[2] = CzEnvSpec::stages(
            [99, 99, 99, 99, 95, 50, 50, 50],
            [80, 80, 80, 60, 0, 0, 0, 0],
            Some(3),
            4,
        );
        let mut ctrl = CzEnvController::new(tone);
        ctrl.bind_voice(5, Some(0), 256);
        chip.write_reg(0x65, hz_to_pitch_reg(330.0));
        ctrl.note_on(&mut chip, true);

        for _ in 0..2_000 {
            chip.tick_sample_with_irq(&mut ctrl);
        }
        assert_eq!(ctrl.runs[5][2].step, 3);
        ctrl.note_off(&mut chip);
        for _ in 0..2_000 {
            chip.tick_sample_with_irq(&mut ctrl);
        }
        assert!(ctrl.runs[5][2].done);
        assert_eq!(chip.dca[5].current, 0);
    }

    #[test]
    fn sysex_263_preserves_encoded_hardware_rates_and_levels() {
        let presets = [
            CzPreset::BrassEnsemble,
            CzPreset::ResoSweepBell,
            CzPreset::ElectricPiano8Stage,
            CzPreset::SplitBassPluck,
            CzPreset::StepArpWaveSeq,
            CzPreset::CosmicNoiseChime,
        ];
        for preset in presets {
            let orig = CzTonePatch::preset(preset);
            let syx = orig.to_sysex_263(0);
            let decoded = CzTonePatch::from_sysex(&syx).expect("valid 263-byte CZ-101 sysex");
            assert_eq!(decoded.mode, orig.mode);
            assert_eq!(decoded.octave, orig.octave);
            assert_eq!(decoded.detune_sign, orig.detune_sign);
            assert_eq!(decoded.detune_semi, orig.detune_semi);
            assert_eq!(decoded.detune_fine, orig.detune_fine);
            assert_eq!(decoded.mod_mode, orig.mod_mode);
            assert_eq!(decoded.vib_wave, orig.vib_wave);
            assert_eq!(decoded.vib_delay, orig.vib_delay);
            assert_eq!(decoded.vib_rate, orig.vib_rate);
            assert_eq!(decoded.vib_depth, orig.vib_depth);
            for l in 0..2 {
                assert_eq!(decoded.line[l].wave, orig.line[l].wave);
                assert_eq!(decoded.line[l].second_wave, orig.line[l].second_wave);
                assert_eq!(decoded.line[l].window, orig.line[l].window);
                assert_eq!(decoded.line[l].alternate, orig.line[l].alternate);
                assert_eq!(decoded.line[l].dca_key, orig.line[l].dca_key);
                assert_eq!(decoded.line[l].dcw_key, orig.line[l].dcw_key);
                for e in 0..3 {
                    let end = orig.line[l].env[e].end as usize;
                    assert_eq!(decoded.line[l].env[e].end, orig.line[l].env[e].end);
                    assert_eq!(decoded.line[l].env[e].sustain, orig.line[l].env[e].sustain);
                    for s in 0..=end {
                        // Hardware rate/level quantization roundtrips to the exact same hardware code!
                        let kind = match e {
                            0 => Upd933IrqEnv::Dco,
                            1 => Upd933IrqEnv::Dcw,
                            _ => Upd933IrqEnv::Dca,
                        };
                        assert_eq!(
                            decoded.line[l].env[e].rate[s],
                            cz_rate_to_hw(kind, orig.line[l].env[e].rate[s]),
                        );
                        if s < end {
                            assert_eq!(
                                decoded.line[l].env[e].level[s],
                                cz_level_to_hw(kind, orig.line[l].env[e].level[s]),
                            );
                        } else {
                            assert_eq!(decoded.line[l].env[e].level[s], 0);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn raw_sysex_preserves_non_panel_codes_and_zero_velocity_is_silent() {
        let mut tone = CzTonePatch::preset(CzPreset::BrassEnsemble);
        tone.raw_hw_codes = true;
        tone.line[0].env[2].rate[0] = 126;
        tone.line[0].env[2].level[0] = 123;
        let imported = CzTonePatch::from_sysex(&tone.to_sysex_263(0)).unwrap();
        assert!(imported.raw_hw_codes);
        assert_eq!(imported.line[0].env[2].rate[0],126);
        assert_eq!(imported.line[0].env[2].level[0],123);
        let mut voice = CzChipVoice::new();
        voice.set_custom_tone(Some(imported));
        let mut rng=1;
        let params=[0.06,0.5,0.72,0.34,0.08,0.28,0.25,0.55];
        for i in 0..2048 {
            assert_eq!(voice.step(220.0,48000.0,true,(i==0).then_some(0.0),&params,&mut rng,false),0.0);
        }
    }

    #[test]
    fn cz_chip_voice_renders_both_macro_and_8stage_sysex_presets_bounded() {
        let mut rng = 0x55aa_1234u32;
        let params = [0.06, 0.50, 0.72, 0.34, 0.08, 0.28, 0.25, 0.55];

        for custom in [
            None,
            Some(CzTonePatch::preset(CzPreset::BrassEnsemble)),
            Some(CzTonePatch::preset(CzPreset::ResoSweepBell)),
            Some(CzTonePatch::preset(CzPreset::StepArpWaveSeq)),
            Some(CzTonePatch::preset(CzPreset::CosmicNoiseChime)),
        ] {
            let mut voice = CzChipVoice::new();
            voice.set_custom_tone(custom);
            let mut peak = 0.0_f32;
            for i in 0..2_400 {
                let gate = i < 1_600;
                let trig = if i == 0 || i == 800 { Some(0.95) } else { None };
                let s = voice.step(220.0, 48_000.0, gate, trig, &params, &mut rng, false);
                assert!((-1.001..=1.001).contains(&s), "unbounded sample {s}");
                let mag = abs_f32(s);
                if mag > peak {
                    peak = mag;
                }
            }
            assert!(peak > 0.03, "silent preset {custom:?}");
            assert!(
                voice.env_ctrl.irq_serviced_steps > 0,
                "IRQ callback never fired for {custom:?}"
            );
        }
    }
}
