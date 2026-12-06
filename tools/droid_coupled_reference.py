#!/usr/bin/env python3
# SPDX-License-Identifier: BSD-3-Clause
# Copyright (c) 2026, Josiah Alan Lee
"""Record Droid's actual Lattice methods, including independent state snapshots.

The C++ driver includes the unmodified coupling.hpp at the pinned source commit.
It supplies phases/controls and records public state; it contains no translated
resonator or coupled-oscillator equations. C++ is only needed for regeneration.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess

SOURCE_COMMIT = "455a9a300db925c5640ad34080f2a59b0a8a6970"
SOURCE_HASHES = {
    "coupling.hpp": "cbd641c78450c89f848801224786d59a36cbe6f994b23ac021c301d41a3777c3",
    "program.hpp": "e230df37e680065ac71c171d7ab5d5661f577c32c7febfb524df26b5ad2e49dd",
}

DRIVER = r'''
#include "coupling.hpp"
#include <iomanip>
#include <iostream>
#include <limits>
#include <string>
#include <vector>

struct Case {
    std::string name;
    int mode=0, frames=128, rate=48000;
    float phase=0, advance=0, offset=0, inc=0;
    std::array<float,3> controls{};
    ld::Lattice initial{};
    bool reset=false;
};
struct Record {
    int frame;
    float phase,output;
    ld::Lattice before,after;
};

static void state(const ld::Lattice& lattice) {
    std::cout<<'[';
    for(float value:lattice.real)std::cout<<value<<',';
    for(float value:lattice.imag)std::cout<<value<<',';
    std::cout<<lattice.previous<<','<<lattice.other<<']';
}
static float run(ld::Lattice& lattice,const Case& c,float phase) {
    const auto& p=c.controls;
    return c.mode==0?lattice.step(phase,c.inc,p[0],p[1],p[2])
                    :lattice.oscillator(phase,c.inc,p[0],p[1],p[2]);
}
static void emit(const Case& c) {
    auto lattice=c.initial;
    if(c.reset){
        for(int frame=0;frame<1024;frame++){
            const float phase=ld::frac(float(frame)*.07f);
            lattice.step(phase,.07f,.8f,.9f,1.f);
            lattice.oscillator(phase,.07f,1.f,.8f,.7f);
        }
        lattice=ld::Lattice{};
    }
    const auto initial=lattice;
    std::vector<Record> records;
    float phase=c.phase;
    for(int frame=0;frame<c.frames;frame++){
        phase=ld::frac(phase+c.advance);
        const float input=ld::frac(phase+c.offset);
        const auto before=lattice;
        const float output=run(lattice,c,input);
        const bool powerOfTwo=((frame+1)&frame)==0;
        if(c.frames<=512||frame<32||powerOfTwo||frame%(c.rate/10)==0||frame==c.frames-1)
            records.push_back({frame,input,output,before,lattice});
        if(!std::isfinite(output)||std::abs(output)>1.f)return std::exit(1);
    }
    std::cout<<"{\"name\":\""<<c.name<<"\",\"mode\":"<<c.mode
        <<",\"frames\":"<<c.frames<<",\"sample_rate\":"<<c.rate
        <<",\"phase\":"<<c.phase<<",\"advance\":"<<c.advance
        <<",\"offset\":"<<c.offset<<",\"inc\":"<<c.inc
        <<",\"controls\":["<<c.controls[0]<<','<<c.controls[1]<<','<<c.controls[2]
        <<"],\"initial\":";
    state(initial);
    std::cout<<",\"reset_before_trace\":"<<(c.reset?"true":"false")<<",\"records\":[";
    bool comma=false;
    for(const auto& record:records){
        if(comma)std::cout<<',';comma=true;
        std::cout<<"{\"frame\":"<<record.frame<<",\"phase\":"<<record.phase
            <<",\"output\":"<<record.output<<",\"before\":";
        state(record.before);std::cout<<",\"after\":";state(record.after);std::cout<<'}';
    }
    std::cout<<"]}";
}

int main() {
    std::cout<<std::setprecision(std::numeric_limits<float>::max_digits10);
    std::vector<Case> cases;
    for(int mode=0;mode<2;mode++){
        for(int mask=0;mask<8;mask++){
            const float x=float(mask&1),z=float((mask>>1)&1),w=float((mask>>2)&1);
            Case c;
            c.name="extremes_"+std::to_string(mode)+"_"+std::to_string(mask);
            c.mode=mode;c.phase=.99f;c.inc=440.f/48000.f;c.advance=c.inc;
            c.offset=mode==1?-.2f:0.f;
            c.controls=mode==0?std::array<float,3>{z,w,.35f+.65f*x}
                              :std::array<float,3>{x,z,w};
            cases.push_back(c);
        }
        for(int rate:{44100,48000,96000}){
            Case c;
            c.name="initial_"+std::to_string(mode)+"_"+std::to_string(rate);
            c.mode=mode;c.frames=512;c.rate=rate;c.inc=261.625565f/float(rate);c.advance=c.inc;
            c.controls=mode==0?std::array<float,3>{.5f,.5f,.35f+.65f*(32.f/127.f)}
                              :std::array<float,3>{32.f/127.f,.5f,.5f};
            cases.push_back(c);
        }
        Case cap;
        cap.name="cap_"+std::to_string(mode);cap.mode=mode;cap.frames=512;
        cap.inc=.2f;cap.advance=cap.inc;cap.controls={1.f,1.f,1.f};
        cases.push_back(cap);
        cap.name="reset_"+std::to_string(mode);cap.reset=true;
        cases.push_back(cap);
        Case zero;
        zero.name="zero_increment_"+std::to_string(mode);zero.mode=mode;
        zero.controls={1.f,1.f,1.f};zero.initial.previous=.75f;
        cases.push_back(zero);
    }
    Case backwards;
    backwards.name="negative_instantaneous_wrap";backwards.mode=1;
    backwards.phase=.75f;backwards.inc=.2f;backwards.initial.other=.01f;
    backwards.controls={1.f,0.f,1.f};cases.push_back(backwards);
    backwards.name="negative_fundamental_increment";backwards.phase=.1f;
    backwards.initial=ld::Lattice{};backwards.inc=-.2f;backwards.advance=-.2f;
    backwards.controls={1.f,1.f,1.f};cases.push_back(backwards);
    for(int rate:{44100,48000,96000})for(int decay=0;decay<3;decay++){
        Case tail;
        tail.name="unexcited_tail_"+std::to_string(rate)+"_"+std::to_string(decay);
        tail.rate=rate;tail.frames=2*rate;tail.inc=440.f/float(rate);
        tail.controls={0.f,float(decay)/2.f,1.f};tail.initial.previous=.75f;
        cases.push_back(tail);
    }
    std::cout<<"{\"cases\":[";
    bool comma=false;
    for(const auto& c:cases){if(comma)std::cout<<',';comma=true;emit(c);}
    std::cout<<"]}\n";
}
'''


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--compiler", default="c++")
    args = parser.parse_args()
    source = args.source.resolve()
    output = args.output.resolve()
    cpp = source / "app/src/main/cpp"
    commit = subprocess.check_output(["git", "-C", str(source), "rev-parse", "HEAD"], text=True).strip()
    if commit != SOURCE_COMMIT:
        raise SystemExit(f"Source commit differs: {commit}")
    for name, expected in SOURCE_HASHES.items():
        actual = hashlib.sha256((cpp / name).read_bytes()).hexdigest()
        if actual != expected:
            raise SystemExit(f"{name} differs from the pinned source: {actual}")
    if subprocess.run(["git", "-C", str(source), "diff", "--quiet", SOURCE_COMMIT,
                       "--", "app/src/main/cpp"], check=False).returncode:
        raise SystemExit("Droid native sources have local changes; use the pinned clean source")
    output.mkdir(parents=True, exist_ok=True)
    driver = output / "droid_coupled_reference.cpp"
    executable = output / "droid_coupled_reference"
    driver.write_text(DRIVER)
    flags = ["-std=c++17", "-O2", "-fno-fast-math", "-ffp-contract=off"]
    subprocess.run([args.compiler, *flags, "-I", str(cpp), str(driver), "-o", str(executable)], check=True)
    observed = json.loads(subprocess.check_output([str(executable)], text=True))
    fixture = bytearray(b"LDCP0001")
    cases = observed["cases"]
    fixture.extend(struct.pack("<I", len(cases)))
    for case in cases:
        records = case["records"]
        fixture.extend(struct.pack("<III", case["mode"], case["frames"], len(records)))
        fixture.extend(struct.pack("<16f", case["sample_rate"], case["phase"],
                                   case["advance"], case["offset"], case["inc"],
                                   *case["controls"], *case["initial"]))
        for record in records:
            fixture.extend(struct.pack("<I18f", record["frame"], record["phase"], record["output"],
                                       *record["before"], *record["after"]))
    path = output / "droid_coupled_455a9a3.bin"
    path.write_bytes(fixture)
    metadata = {
        "source_commit": SOURCE_COMMIT,
        "source_hashes": SOURCE_HASHES,
        "compiler": subprocess.check_output([args.compiler, "--version"], text=True).splitlines()[0],
        "flags": flags,
        "fixture_sha256": hashlib.sha256(fixture).hexdigest(),
        "fixture_bytes": len(fixture),
        "cases": [{key: value for key, value in case.items() if key != "records"} | {
            "recorded_frames": [record["frame"] for record in case["records"]]
        } for case in cases],
    }
    (output / "droid_coupled_reference.json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(f"Wrote {path}: {len(cases)} cases, {len(fixture)} bytes")


if __name__ == "__main__":
    main()
