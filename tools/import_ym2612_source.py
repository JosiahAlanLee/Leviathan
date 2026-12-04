#!/usr/bin/env python3
"""Import the reviewed OPN2 source from Carbon's exact archive, not its rack diff."""
import argparse
import hashlib
from pathlib import Path
import zipfile

ARCHIVE_SHA = '3bec984c33163a16fecb7bb0d3e7dd6ee89bd950246a919cb387af7e83cc2d8f'
SOURCE_SHA = '39339ddf5a330c30c5cc4358bb641e9d66ba9eb4eb91fbac37641e6b41c87f92'
MEMBER = '0001-dsp-add-ym2612-genesis-dac-and-1996-crt-tv-speaker.patch'
PATH = 'crates/leviathan-dsp/src/ym2612.rs'


def extract(archive):
    if hashlib.sha256(archive.read_bytes()).hexdigest() != ARCHIVE_SHA:
        raise ValueError('Archive differs from reviewed input')
    with zipfile.ZipFile(archive) as z:
        patch = z.read(MEMBER).decode('utf-8')
    marker = f'diff --git a/{PATH} b/{PATH}\n'
    section = patch.split(marker, 1)[1].split('\ndiff --git ', 1)[0]
    lines = section.splitlines()
    i = lines.index('@@ -0,0 +1,3244 @@')
    body = lines[i+1:]
    # git-format patch signatures are not source lines.
    added = []
    for line in body:
        if not line.startswith('+'):
            break
        added.append(line[1:])
    if len(added) != 3244:
        raise ValueError(f'Unexpected source length: {len(added)}')
    source = '\n'.join(added) + '\n'
    if hashlib.sha256(source.encode()).hexdigest() != SOURCE_SHA:
        raise ValueError('Extracted source checksum mismatch')
    return source


def refactor(s):
    def replace(old, new):
        nonlocal s
        if s.count(old) != 1:
            raise ValueError(f'Expected exactly one anchor: {old[:80]}')
        s = s.replace(old, new, 1)

    def cut(start, end, new=''):
        nonlocal s
        a = s.index(start)
        b = s.index(end, a)
        s = s[:a] + new + s[b:]

    cut('// Register-level stereo integer parity', 'use leviathan_core::SoundLock;', '''// Register logic adapted from pinned ymfm. Executable differential parity
// and hardware fidelity are not established by this import.

//! OPN2 register engine and independent native PCM/compact voice sources.
//! Board and CRT processing live in separate modules; no rack-wide preset.

''')
    replace('use crate::lock_param;', '''use crate::lock_param;
use crate::genesis_dac::NativeDac;
use crate::opn2_source::Opn2Source;
pub use crate::genesis_dac::{ladder_code as ym2612_dac_discontinuity, ladder_code_ac as ym2612_dac_discontinuity_ac};''')
    replace('const CRT_COMB_LEN: usize = 256;\n', '')
    cut('#[inline]\nfn flush_subnormal(', '/// Deterministic '+chr(96)+'lowbias32'+chr(96))
    cut('/// Exact NMOS YM2612 9-bit multiplexed DAC', '/// Converts a target fundamental frequency')
    cut('    /// Generates one native stereo '+chr(96)+'[left, right]'+chr(96)+' sample', '    #[inline]\n    pub fn generate_sample_timed', '''    /// Native slot source. No DAC, board, or speaker transfer is applied here.
    /// Call once per native sample. Select carrier format using NativeDac.
    pub fn generate_slots(&mut self, format: NativeDac) -> [[i32; 2]; 6] {
        self.clock_engine(ALL_CHANNELS);
        let (shift, clip) = format.carrier_format();
        let mut slots = [[0i32; 2]; 6];
        for ch in 0..CHANNEL_COUNT {
            if ch == 5 && self.dac_enable {
                let code = i32::from(((self.dac_data << 7) as i16) >> 7);
                slots[ch] = [if self.regs.ch_output_0(0x102) != 0 { code } else { 0 },
                             if self.regs.ch_output_1(0x102) != 0 { code } else { 0 }];
            } else if self.active_channels & (1 << ch) != 0 {
                self.output_channel_4op(ch, shift, clip, &mut slots[ch]);
            }
        }
        slots
    }

    /// Convenience register-level output. The configured chip variant selects
    /// its native DAC format, but callers can use generate_slots independently.
    pub fn generate_sample(&mut self) -> [i32; 2] {
        let dac = match self.variant {
            Opn2Variant::Ym2612 => NativeDac::NmosLadder,
            Opn2Variant::Ym3438 => NativeDac::Linear9,
            Opn2Variant::Ymf276 => NativeDac::Linear14,
        };
        dac.convert(self.generate_slots(dac))
    }

''')
    cut('        let step = master_clocks as i32;', '\n    }\n\n    /// Native slot source.', '''        let mut remaining = master_clocks;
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
        }''')
    cut('/// Compact ('+chr(96)+'28 B'+chr(96)+') host-rate Sega Genesis', '/// Hardware register parameters for a single OPN2 operator', '''impl Opn2Source for Ym2612Core {
    fn next_slots(&mut self, shift: u32, clip: i32) -> [[i32; 2]; 6] {
        let format = if (shift, clip) == (0, 8191) { NativeDac::Linear14 } else { NativeDac::Linear9 };
        let slots = self.generate_slots(format);
        let clocks = u32::from(self.clock_prescale.max(1)) * OPERATOR_COUNT as u32;
        self.advance_clocks(clocks);
        slots
    }
}

''')
    # Compact source remains separately callable; no CRT or board references.
    cut('        if let Some(vel) = trigger {', '            self.velocity_tl_atten =', '''        if let Some(v) = trigger.filter(|v| v.is_finite() && *v > 0.0) {
            let v = v.clamp(0.0, 1.0);
''')
    replace('} else if release_on_gate_off && !gate && self.key_held {', '} else if self.key_held && (trigger.is_some() || (!gate && (release_on_gate_off || self.custom_patch.is_some()))) {')
    cut('        if !self.primed {', '        let ratio = (GENESIS_SAMPLE_RATE_HZ', '''        if !self.primed {
            self.primed = true;
            self.phase_q32 = 0;
        }

''')
    replace('let sample = (pcm as f32 * (1.0_f32 / 8_192.0_f32)).clamp(-1.5_f32, 1.5_f32);', 'let sample = pcm as f32 * (1.0_f32 / 8_448.0_f32);')
    # Tests for extracted stages are in their respective modules.
    replace('        assert_eq!(quantize_ym2612_ladder_f32(0.0_f32), 0.0_f32);\n        assert_eq!(quantize_ym2612_ladder_f32(f32::NAN), 0.0_f32);\n', '')
    cut('    #[test]\n    fn crt_tv_speaker_rolls_off', '    #[test]\n    fn fm_genesis_voice_drains')
    replace('    #[test]\n    fn channel_6_dac_and_z80_pcm_streamer', '''    #[test]
    fn native_slots_can_select_converter_without_board_or_tv() {
        let mut core = Ym2612Core::new();
        assert_eq!(core.generate_slots(NativeDac::Linear9), [[0;2];6]);
        assert_eq!(core.generate_sample(), [504;2]);
        core.set_variant(Opn2Variant::Ym3438);
        assert_eq!(core.generate_sample(), [0;2]);
    }

    #[test]
    fn channel_6_dac_and_z80_pcm_streamer''')
    return s


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archive', type=Path)
    parser.add_argument('--repo', type=Path, required=True)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    source = refactor(extract(args.archive))
    dest = args.repo / PATH
    lib = dest.with_name('lib.rs')
    old = lib.read_text()
    if 'pub mod genesis_dac;' not in old or 'pub mod opn2_source;' not in old:
        raise SystemExit('Apply the modular-stage PR first')
    if dest.exists() or 'pub mod ym2612;' in old:
        raise SystemExit('OPN2 module already exists; refusing to overwrite')
    print(f'{PATH}: {len(source.splitlines())} lines; sha256 {hashlib.sha256(source.encode()).hexdigest()}')
    if not args.check:
        dest.write_text(source)
        lib.write_text(old.replace('pub mod opn2_source;', 'pub mod opn2_source;\npub mod ym2612;', 1))
        print('Imported standalone OPN2 source. Review and run cargo checks before commit.')


if __name__ == '__main__':
    main()
