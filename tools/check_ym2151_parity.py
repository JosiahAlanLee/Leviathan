#!/usr/bin/env python3
"""Compare native stereo samples with a separate pinned ymfm C++ executable.

Requires a local, clean ymfm checkout at PIN, C++17 compiler and Cargo.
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
#include "ymfm_opm.h"
#include <iostream>
#include <memory>
#include <string>
int main() {
    ymfm::ymfm_interface intf;
    auto chip = std::make_unique<ymfm::ym2151>(intf);
    chip->reset();
    std::string command;
    while (std::cin >> command) {
        if (command == "R") {
            chip.reset();
            chip = std::make_unique<ymfm::ym2151>(intf);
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
                ymfm::ym2151::output_data out;
                chip->generate(&out);
                std::cout << out.data[0] << ' ' << out.data[1] << '\n';
            }
        } else return 2;
    }
}
"""

def channel(ch, alg, pan, feedback, pitch=0x4a, noise=False):
    commands = [(0x20 + ch, pan | ((feedback & 7) << 3) | alg),
                (0x28 + ch, pitch), (0x30 + ch, 0x54), (0x38 + ch, 0x73)]
    for slot, offset in enumerate((0, 16, 8, 24)):
        addr = ch + offset
        commands.extend([(0x40 + addr, (slot << 4) | (slot + 1)),
                         (0x60 + addr, 8 + 7 * slot),
                         (0x80 + addr, 0x80 | (28 + slot)),
                         (0xa0 + addr, 0x80 | (9 + slot)),
                         (0xc0 + addr, (slot << 6) | (5 + slot)),
                         (0xe0 + addr, 0x45 + slot)])
    if noise:
        commands.append((0x0f, 0x9b))
    commands.append((8, 0x78 | ch))
    return commands

def scenario(alg, pan, wave, noise=False, multi=False):
    yield "R"
    def write(reg, value):
        return f"W {reg} {value}"
    for reg, value in [(0x18, 0xce), (0x19, 0x3d), (0x19, 0xe5), (0x1b, wave)]:
        yield write(reg, value)
    channels = range(8) if multi else (7 if noise else 0,)
    for ch in channels:
        for reg, value in channel(ch, alg, pan, ch if multi else 6,
                                   pitch=0x4a if not multi else 0x31 + ch,
                                   noise=noise):
            yield write(reg, value)
    yield "S 2048"
    for ch in channels:
        yield write(0x28 + ch, 0x4e)
        yield write(0x30 + ch, 0xfc)
    yield "S 1024"
    for ch in channels:
        yield write(8, ch)
    yield "S 1024"
    for ch in channels:
        yield write(8, 0x78 | ch)
    yield "S 1024"
    for ch in channels:
        yield write(8, ch)
    yield "S 8192"

def cases():
    for alg in range(8):
        for pan in (0x40, 0x80, 0xc0):
            yield f"alg{alg}-pan{pan:02x}", scenario(alg, pan, alg % 4)
    yield "channel7-noise", scenario(7, 0xc0, 3, noise=True)
    yield "all-channels", scenario(7, 0xc0, 2, multi=True)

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
        cpp = td / "opm.cpp"
        cpp.write_text(CPP)
        reference = td / ("opm.exe" if os.name == "nt" else "opm")
        subprocess.run([args.cxx, "-std=c++17", "-O2", "-I", str(upstream / "src"),
                        str(cpp), str(upstream / "src/ymfm_opm.cpp"), "-o", str(reference)], check=True)
        target = td / "cargo-target"
        subprocess.run(["cargo", "build", "-q", "-p", "leviathan-dsp", "--example", "opm_trace",
                        "--target-dir", str(target)], cwd=ROOT, check=True)
        rust = target / "debug" / "examples" / ("opm_trace.exe" if os.name == "nt" else "opm_trace")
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
