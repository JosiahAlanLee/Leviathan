#!/usr/bin/env python3
"""Compare native stereo samples with a separate pinned ymfm C++ executable.

Requires a local, clean ymfm checkout at PIN, C++17 compiler and Cargo.
The Rust runner explicitly selects PinnedYmfm fixed-frequency scaling.
This comparator does not establish corrected nominal-Hz hardware parity.
No downloads; the comparator does not execute code from network responses.
"""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

PIN = "81aec25ccbb98f4873a255f7551ac4dadac59b4a"
ROOT = Path(__file__).resolve().parents[1]
CPP = r"""
#include "ymfm_opz.h"
#include <iostream>
#include <memory>
#include <string>
int main() {
    ymfm::ymfm_interface intf;
    auto chip = std::make_unique<ymfm::ym2414>(intf);
    chip->reset();
    std::string command;
    while (std::cin >> command) {
        if (command == "R") {
            chip.reset();
            chip = std::make_unique<ymfm::ym2414>(intf);
            chip->reset();
        } else if (command == "W") {
            unsigned reg, data;
            if (!(std::cin >> reg >> data) || reg > 255 || data > 255) return 2;
            chip->write_address(static_cast<uint8_t>(reg));
            chip->write_data(static_cast<uint8_t>(data));
        } else if (command == "S") {
            unsigned count;
            if (!(std::cin >> count)) return 2;
            for (unsigned i = 0; i < count; ++i) {
                ymfm::ym2414::output_data out;
                chip->generate(&out);
                std::cout << out.data[0] << ' ' << out.data[1] << '\n';
            }
        } else return 2;
    }
}
"""

def channel(ch, alg, pan, wave, fixed=False, noise=False):
    # 0x08 selects the channel and copies envelope shadow registers.
    # 0x40 alternate write arms shadow, alternate 0xC0 stores EGS/REV,
    # and 0xE0 commits D1L/RR. 0x20 bit 6 gates the selected channel.
    commands = [(8, ch), (0x28 + ch, 0x4a),
                (0x30 + ch, 0x54 | (1 if pan == "both" else 0)),
                (0x38 + ch, 0x43), (0x38 + ch, 0x80 | 0x32)]
    for slot, offset in enumerate((0, 16, 8, 24)):
        addr = ch + offset
        fix = fixed and slot == 1
        commands.extend([
            (0x80 + addr, 0x80 | (0x20 if fix else 0) | 31),
            (0xa0 + addr, 0x80 | (9 + slot)),
            (0x60 + addr, 8 + 7 * slot),
            (0x40 + addr, 12 if fix else ((slot << 4) | (slot + 1))),
            (0x40 + addr, 0x80 | (((wave + slot) & 7) << 4) | slot),
            (0xc0 + addr, (slot << 6) | 3),
            (0xc0 + addr, 0x20 | ((slot & 3) << 6) | 5),
            (0xe0 + addr, 0x48 + slot),
        ])
    if noise:
        commands.append((0x0f, 0x93))
    commands.extend([(8, ch), (0x20 + ch, (0x80 if pan == "right" else 0) | 0x40 | 0x30 | alg)])
    return commands


def scenario(alg, pan, wave, lfo_wave=2, noise=False, multi=False, fixed=False):
    yield "R"
    def write(reg, value):
        return f"W {reg} {value}"
    for reg, value in [(0x18, 0xce), (0x19, 0x3d), (0x19, 0xe5),
                       (0x16, 0xb4), (0x17, 0x29), (0x17, 0xc3),
                       (0x1b, 0x30 | lfo_wave | (lfo_wave << 2))]:
        yield write(reg, value)
    channels = range(8) if multi else (7 if noise else 0,)
    key_base = (0x80 if pan == "right" else 0) | 0x30 | alg
    for ch in channels:
        for reg, value in channel(ch, alg, pan, wave, fixed=fixed, noise=noise):
            yield write(reg, value)
    yield "S 4096"
    for ch in channels:
        yield write(0x28 + ch, 0x4e)
        yield write(0x30 + ch, 0xfc | (1 if pan == "both" else 0))
    yield "S 2048"
    for ch in channels:
        yield write(8, ch)
        yield write(0x20 + ch, key_base)
    yield "S 2048"
    for ch in channels:
        yield write(8, ch)
        yield write(0x20 + ch, key_base | 0x40)
    yield "S 2048"
    for ch in channels:
        yield write(8, ch)
        yield write(0x20 + ch, key_base)
    yield "S 8192"


def cases():
    for alg in range(8):
        for pan in ("both", "right", "off"):
            yield f"alg{alg}-{pan}", scenario(alg, pan, alg, alg % 4)
    for wave in range(8):
        yield f"wave{wave}-dual-lfo", scenario(7, "both", wave, 3)
    yield "channel7-noise", scenario(7, "both", 6, 3, noise=True)
    yield "all-channels", scenario(7, "both", 0, 2, multi=True)
    yield "fixed-reference-scaling", scenario(4, "both", 0, 2, fixed=True)

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--ymfm", type=Path, required=True)
    p.add_argument("--cxx", default=os.environ.get("CXX", "c++"))
    args = p.parse_args()
    upstream = args.ymfm.resolve()
    actual = subprocess.check_output(["git", "-C", str(upstream), "rev-parse", "HEAD"], text=True).strip()
    if actual != PIN:
        raise SystemExit(f"Expected ymfm {PIN}; got {actual}")
    if subprocess.check_output(["git", "-C", str(upstream), "status", "--porcelain", "--untracked-files=no"], text=True).strip():
        raise SystemExit("ymfm checkout has local modifications")
    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        cpp = td / "opz.cpp"
        cpp.write_text(CPP)
        reference = td / ("opz.exe" if os.name == "nt" else "opz")
        subprocess.run([args.cxx, "-std=c++17", "-O2", "-I", str(upstream / "src"),
                        str(cpp), str(upstream / "src/ymfm_opz.cpp"), "-o", str(reference)], check=True)
        target = td / "cargo-target"
        subprocess.run(["cargo", "build", "-q", "-p", "leviathan-dsp", "--example", "opz_trace",
                        "--target-dir", str(target)], cwd=ROOT, check=True)
        rust = target / "debug" / "examples" / ("opz_trace.exe" if os.name == "nt" else "opz_trace")
        failed = 0
        samples = 0
        for name, commands in cases():
            trace = "\n".join(commands) + "\n"
            a = subprocess.check_output([str(reference)], input=trace, text=True).splitlines()
            b = subprocess.check_output([str(rust)], input=trace, text=True).splitlines()
            mismatch = next((i for i, (x,y) in enumerate(zip(a,b)) if x != y), None)
            if mismatch is not None or len(a) != len(b):
                failed += 1
                print(f"FAIL {name}: first differing frame {mismatch}; lengths {len(a)}/{len(b)}")
                if mismatch is not None:
                    print(f"  ymfm {a[mismatch]} vs Rust {b[mismatch]}")
            else:
                samples += len(a)
                print(f"PASS {name}: {len(a)} frames")
        print(f"{samples} matched frames; {failed} failed cases")
        return int(failed != 0)

if __name__ == "__main__":
    raise SystemExit(main())
