#!/usr/bin/env python3
# SPDX-License-Identifier: BSD-3-Clause
# Copyright (c) 2026, Josiah Alan Lee
"""Observe the pinned Droid memory.hpp analyzer and imprint interpolator.

The driver calls the original public capture/analyze/target/advance/sample
methods. No analysis or interpolation equation is transcribed into an oracle.
Impulse responses cover every analysis-kernel cell without exposing private
C++ state. C++ is required only to regenerate this fixture.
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
    "memory.hpp": "26e907503530b961d6680b9b9d1781a2dc6685170c315bbe01f14a1740ae4397",
    "program.hpp": "e230df37e680065ac71c171d7ab5d5661f577c32c7febfb524df26b5ad2e49dd",
}

DRIVER = r'''
#include "memory.hpp"
#include <iomanip>
#include <iostream>
#include <limits>

template<size_t N> static void array(const std::array<float,N>& values) {
    std::cout << '[';
    for(size_t i=0;i<N;i++){if(i)std::cout<<',';std::cout<<values[i];}
    std::cout << ']';
}

int main() {
    std::cout<<std::setprecision(std::numeric_limits<double>::max_digits10);
    ld::ImprintAnalyzer analyzer;
    constexpr float impulse=.3125f;
    std::cout<<"{\"impulse\":"<<impulse<<",\"kernels\":[";
    for(int at=0;at<128;at++){
        if(at)std::cout<<',';
        ld::AudioMemory memory(8000);
        for(int i=0;i<128;i++)memory.capture(i==at?impulse:0.f,1,0,0);
        array(analyzer.analyze(memory,0,.5f));
    }
    std::array<float,257> pattern{};
    for(int i=0;i<257;i++)
        pattern[i]=.4f*ld::sn(i*3/257.f)+.22f*ld::sn(i*7/257.f+.125f)
                   +.15f*(i%5==0?1.f:-1.f)+.08f;
    std::cout<<"],\"pattern\":";array(pattern);
    std::cout<<",\"rates\":[";
    bool comma=false;
    for(int rate:{8000,48000,192000}){
        if(comma)std::cout<<',';
        comma=true;
        ld::AudioMemory memory{float(rate)};
        float dc=1.f-std::exp(-ld::twopi*12.f/float(rate));
        struct Stage {bool clear;int frames,mode;float retention;};
        std::array<Stage,9> stages{{
            {false,127,1,0.f},{false,1,1,0.f},{false,129,1,0.f},
            {false,2*rate+37,1,0.f},{false,2*rate+9,2,.64f},
            {false,100,0,1.f},{true,0,1,0.f},
            {false,256,1,0.f},{false,64,2,1.f}
        }};
        size_t frame=0;
        std::cout<<"{\"rate\":"<<rate<<",\"stages\":[";
        for(size_t stage=0;stage<stages.size();stage++){
            if(stage)std::cout<<',';
            const auto& s=stages[stage];
            if(s.clear)memory.clear();
            for(int i=0;i<s.frames;i++,frame++)
                memory.capture(pattern[frame%pattern.size()],s.mode,s.retention,dc);
            std::cout<<"{\"clear\":"<<(s.clear?1:0)<<",\"frames\":"<<s.frames
                     <<",\"mode\":"<<s.mode<<",\"retention\":"<<s.retention
                     <<",\"dc\":"<<dc<<",\"count\":"<<memory.count()
                     <<",\"head\":"<<memory.end()<<",\"version\":"<<memory.version()
                     <<",\"cases\":[";
            bool casecomma=false;
            for(float x:{0.f,.125f,.5f,.875f,1.f})
                for(float tilt:{0.f,.25f,.5f,.75f,1.f}){
                    if(casecomma)std::cout<<',';
                    casecomma=true;
                    std::cout<<"{\"x\":"<<x<<",\"tilt\":"<<tilt<<",\"coefficients\":";
                    array(analyzer.analyze(memory,x,tilt));std::cout<<'}';
                }
            std::cout<<"]}";
        }
        std::cout<<"]}";
    }
    std::cout<<"],\"traces\":[";comma=false;
    ld::AudioMemory memory(8000);
    for(int i=0;i<2048;i++)memory.capture(pattern[i%257],1,0,.01f);
    struct Segment {int frames,bank;unsigned version;float persistence;};
    const std::array<Segment,8> segments{{
        {1,0,0,0.f},{17,0,0,.5f},{63,0,0,1.f},{256,0,0,.2f},
        {11,3,0,.6f},{127,3,1,.8f},{300,3,1,0.f},{300,1,8,1.f}
    }};
    for(float inc:{0.f,.01f,.04f,.055f,.12f,.2f,.4f,.44f,.48f}){
        if(comma)std::cout<<',';
        comma=true;
        ld::ImprintState state;
        int total=0;
        std::cout<<"{\"increment\":"<<inc<<",\"segments\":[";
        for(size_t segment=0;segment<segments.size();segment++){
            if(segment)std::cout<<',';
            const auto& s=segments[segment];
            auto next=analyzer.analyze(memory,float(segment)/7.f,float(segment%3)*.5f);
            state.target(next,s.bank,s.version,s.persistence);
            std::cout<<"{\"next\":";array(next);
            std::cout<<",\"bank\":"<<s.bank<<",\"version\":"<<s.version
                     <<",\"persistence\":"<<s.persistence<<",\"points\":[";
            int previous=-1;bool pointcomma=false;
            for(int frame=0;frame<s.frames;frame++,total++){
                state.advance();
                if(frame<4||frame%17==0||frame==255||frame==s.frames-1){
                    if(pointcomma)std::cout<<',';
                    pointcomma=true;
                    float phase=float((total*37)%521)/521.f;
                    std::cout<<"{\"advances\":"<<frame-previous<<",\"phase\":"<<phase
                             <<",\"value\":";array(state.value);
                    std::cout<<",\"delta\":";array(state.delta);
                    std::cout<<",\"remaining\":"<<state.remaining
                             <<",\"sample\":"<<state.sample(phase,inc)<<'}';
                    previous=frame;
                }
            }
            std::cout<<"]}";
        }
        std::cout<<"]}";
    }
    std::cout<<"]}\n";
}
'''


def run(command: list[str]) -> str:
    return subprocess.check_output(command, text=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    source = args.source.resolve()
    output = args.output.resolve()
    if run(["git", "-C", str(source), "rev-parse", "HEAD"]).strip() != SOURCE_COMMIT:
        raise SystemExit(f"Droid source must be checked out at {SOURCE_COMMIT}")
    headers = source / "app/src/main/cpp"
    for name, expected in SOURCE_HASHES.items():
        actual = hashlib.sha256((headers / name).read_bytes()).hexdigest()
        if actual != expected:
            raise SystemExit(f"Pinned source hash mismatch: {name}: {actual}")
    output.mkdir(parents=True, exist_ok=True)
    driver = output / "droid_imprint_reference.cpp"
    executable = output / "droid_imprint_reference"
    driver.write_text(DRIVER)
    flags = ["-std=c++17", "-O2", "-ffp-contract=off", "-Wall", "-Wextra", "-Werror"]
    subprocess.run([args.cxx, *flags, "-I", str(headers), str(driver), "-o", str(executable)], check=True)
    reference = json.loads(run([str(executable)]))
    binary = bytearray(b"LDIMP001")

    def u32(value: int) -> None:
        binary.extend(struct.pack("<I", value))

    def u64(value: int) -> None:
        binary.extend(struct.pack("<Q", value))

    def f32(*values: float) -> None:
        binary.extend(struct.pack("<" + "f" * len(values), *values))

    f32(reference["impulse"])
    u32(len(reference["kernels"]))
    for coefficients in reference["kernels"]:
        f32(*coefficients)
    u32(len(reference["pattern"]))
    f32(*reference["pattern"])
    u32(len(reference["rates"]))
    for rate in reference["rates"]:
        u32(rate["rate"])
        u32(len(rate["stages"]))
        for stage in rate["stages"]:
            for name in ["clear", "frames", "mode"]:
                u32(stage[name])
            f32(stage["retention"], stage["dc"])
            u32(stage["count"])
            u64(stage["head"])
            u32(stage["version"])
            u32(len(stage["cases"]))
            for case in stage["cases"]:
                f32(case["x"], case["tilt"], *case["coefficients"])
    u32(len(reference["traces"]))
    for trace in reference["traces"]:
        f32(trace["increment"])
        u32(len(trace["segments"]))
        for segment in trace["segments"]:
            f32(*segment["next"])
            u32(segment["bank"])
            u32(segment["version"])
            f32(segment["persistence"])
            u32(len(segment["points"]))
            for point in segment["points"]:
                u32(point["advances"])
                f32(point["phase"], *point["value"], *point["delta"])
                u32(point["remaining"])
                f32(point["sample"])
    binary_path = output / "droid_imprint_455a9a3.bin"
    binary_path.write_bytes(binary)
    metadata = {
        "source_commit": SOURCE_COMMIT,
        "source_hashes_sha256": SOURCE_HASHES,
        "compiler": run([args.cxx, "--version"]).splitlines()[0],
        "flags": flags,
        "fixture_sha256": hashlib.sha256(binary).hexdigest(),
        "impulse_responses": len(reference["kernels"]),
        "sample_rates": [r["rate"] for r in reference["rates"]],
        "analysis_stages_each": len(reference["rates"][0]["stages"]),
        "analysis_cases": sum(len(s["cases"]) for r in reference["rates"] for s in r["stages"]),
        "state_traces": len(reference["traces"]),
        "state_frames_each": 1075,
        "state_checkpoints": sum(len(s["points"]) for t in reference["traces"] for s in t["segments"]),
    }
    (output / "droid_imprint_455a9a3.json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(f"Wrote {binary_path} ({len(binary)} bytes), SHA-256 {metadata['fixture_sha256']}")


if __name__ == "__main__":
    main()
