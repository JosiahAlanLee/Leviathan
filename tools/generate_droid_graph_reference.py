#!/usr/bin/env python3
# SPDX-License-Identifier: BSD-3-Clause
# Copyright (c) 2026, Josiah Alan Lee
"""Observe GraphState::process in the unmodified, pinned Droid program.hpp.

The fixture records supplied input/control coefficients and the original C++
output/state. Its driver does not reproduce any shaper or filter equation.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess

SOURCE_COMMIT = "455a9a300db925c5640ad34080f2a59b0a8a6970"
SOURCE_HASH = "e230df37e680065ac71c171d7ab5d5661f577c32c7febfb524df26b5ad2e49dd"

DRIVER = r'''
#include "program.hpp"
#include <iomanip>
#include <iostream>
#include <limits>

static void emit(int shape,int filter,int rate,bool tiny) {
    ld::GraphState graph{};
    if(tiny){graph.low=1.e-21f;graph.band=-1.e-21f;}
    const int frames=tiny?16:256;
    std::cout<<"{\"shape\":"<<shape<<",\"filter\":"<<filter<<",\"sample_rate\":"<<rate
        <<",\"tiny_state\":"<<(tiny?"true":"false")
        <<",\"initial\":["<<graph.low<<','<<graph.dc<<','<<graph.band<<"],\"frames\":[";
    const float dcCoef=1.f-std::exp(-ld::twopi*12.f/float(rate));
    for(int frame=0;frame<frames;frame++){
        float input=0,aux=0,drive=0,g=0,k=2.f;
        if(tiny){g=.001f;}
        else if(frame<64){
            input=frame<32?0.f:.6f;aux=.75f;drive=float(frame)/63.f;
            g=std::tan(ld::pi*30.f/float(rate));
        }else if(frame<128){
            input=.2f+.8f*ld::sn(float(frame-64)*.03125f);
            aux=ld::sn(float(frame-64)*.040625f);drive=.5f;k=1.15f;
            const float hz=std::min(float(rate)*.4f,30.f*std::pow(600.f,.6f));
            g=std::tan(ld::pi*hz/float(rate));
        }else if(frame<192){
            input=(frame&4)?-1.f:1.f;aux=(frame&8)?-1.f:1.f;
            drive=1.f;k=2.f-1.7f;g=std::tan(ld::pi*.4f);
        }else{
            g=std::tan(ld::pi*1800.f/float(rate));
        }
        const float output=graph.process(input,aux,shape,filter,drive,g,k,dcCoef);
        if(!std::isfinite(output)||!std::isfinite(graph.low)||!std::isfinite(graph.dc)
            ||!std::isfinite(graph.band))std::exit(1);
        if(frame)std::cout<<',';
        std::cout<<'['<<input<<','<<aux<<','<<drive<<','<<g<<','<<k<<','<<dcCoef<<','
            <<output<<','<<graph.low<<','<<graph.dc<<','<<graph.band<<']';
    }
    std::cout<<"]}";
}

int main() {
    std::cout<<std::setprecision(std::numeric_limits<float>::max_digits10)<<"{\"cases\":[";
    bool comma=false;
    for(int shape=0;shape<4;shape++)for(int filter=0;filter<4;filter++)
        for(int rate:{44100,48000,96000}){
            if(comma)std::cout<<',';comma=true;emit(shape,filter,rate,false);
        }
    for(int filter=0;filter<4;filter++){std::cout<<',';emit(0,filter,48000,true);}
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
    actual = hashlib.sha256((cpp / "program.hpp").read_bytes()).hexdigest()
    if actual != SOURCE_HASH:
        raise SystemExit(f"program.hpp differs from the pinned source: {actual}")
    if subprocess.run(["git", "-C", str(source), "diff", "--quiet", SOURCE_COMMIT,
                       "--", "app/src/main/cpp"], check=False).returncode:
        raise SystemExit("Droid native sources have local changes; use the pinned clean source")
    output.mkdir(parents=True, exist_ok=True)
    driver = output / "droid_graph_reference.cpp"
    executable = output / "droid_graph_reference"
    driver.write_text(DRIVER)
    flags = ["-std=c++17", "-O2", "-fno-fast-math", "-ffp-contract=off"]
    subprocess.run([args.compiler, *flags, "-I", str(cpp), str(driver), "-o", str(executable)], check=True)
    observed = json.loads(subprocess.check_output([str(executable)], text=True))
    fixture = bytearray(b"LDGR0001")
    cases = observed["cases"]
    fixture.extend(struct.pack("<I", len(cases)))
    for case in cases:
        fixture.extend(struct.pack("<III4f", case["shape"], case["filter"], len(case["frames"]),
                                   case["sample_rate"], *case["initial"]))
        for frame in case["frames"]:
            fixture.extend(struct.pack("<10f", *frame))
    path = output / "droid_graph_455a9a3.bin"
    path.write_bytes(fixture)
    metadata = {
        "source_commit": SOURCE_COMMIT,
        "source_hashes": {"program.hpp": SOURCE_HASH},
        "compiler": subprocess.check_output([args.compiler, "--version"], text=True).splitlines()[0],
        "flags": flags,
        "fixture_sha256": hashlib.sha256(fixture).hexdigest(),
        "fixture_bytes": len(fixture),
        "cases": [{key: value for key, value in case.items() if key != "frames"} | {
            "frames": len(case["frames"])
        } for case in cases],
    }
    (output / "droid_graph_reference.json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(f"Wrote {path}: {len(cases)} cases, {len(fixture)} bytes")


if __name__ == "__main__":
    main()
