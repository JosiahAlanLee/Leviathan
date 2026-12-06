#!/usr/bin/env python3
# SPDX-License-Identifier: BSD-3-Clause
# Copyright (c) 2026, Josiah Alan Lee
"""Observe the pinned Droid AudioMemory and GranularVoice C++ implementation.

The compiled driver calls the original public capture/read/location/sample
methods. It records the actual outputs and public grain state; there is no
translated capture or granular algorithm in this reference generator.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import subprocess

SOURCE_COMMIT = "455a9a300db925c5640ad34080f2a59b0a8a6970"
SOURCE_HASHES = {
    "memory.hpp": "26e907503530b961d6680b9b9d1781a2dc6685170c315bbe01f14a1740ae4397",
    "program.hpp": "e230df37e680065ac71c171d7ab5d5661f577c32c7febfb524df26b5ad2e49dd",
}

DRIVER = r'''
#include "memory.hpp"
#include <cstring>
#include <iostream>
#include <limits>

static void u32(uint32_t x) { for(int k=0;k<4;k++)std::cout.put(char(x>>(8*k))); }
static void u64(uint64_t x) { for(int k=0;k<8;k++)std::cout.put(char(x>>(8*k))); }
static void f32(float x) { uint32_t bits;std::memcpy(&bits,&x,4);u32(bits); }
static void f64(double x) { uint64_t bits;std::memcpy(&bits,&x,8);u64(bits); }
// A deterministic input signal; no source synthesis formula is copied here.
static float input(uint32_t n) {
    return float(int((n*17u)%257u)-128)/128.f*.34f
         + float(int((n*7u)%113u)-56)/56.f*.13f;
}
static float stimulus(uint32_t n, bool invalid) {
    if(invalid){
        if(n%7==0)return std::numeric_limits<float>::quiet_NaN();
        if(n%7==1)return std::numeric_limits<float>::infinity();
        if(n%7==2)return -std::numeric_limits<float>::infinity();
    }
    return input(n);
}
struct Event { uint32_t count;int mode;float retention;bool clear=false,invalid=false; };
static void memory_cases() {
    u32(5);
    for(int rate:{8000,44100,48000,96000,192000}) {
        ld::AudioMemory mem{float(rate)};
        const uint32_t capacity=uint32_t(mem.capacity());
        const float dc=1.f-std::exp(-2.f*ld::pi*12.f/float(rate));
        const Event events[]{
            {0,1,.5f},{31,1,.5f},{33,1,.5f},{63,2,1.f},{1,2,1.f},
            {capacity-128,1,.5f},{capacity/3,2,0.f},{capacity/3,2,.5f},
            {capacity,2,1.f},{31,0,.75f},{0,0,.75f,true},
            {63,2,1.f},{1,2,1.f},{23,1,.5f,false,true}
        };
        u32(uint32_t(rate));u32(capacity);f32(dc);u32(uint32_t(std::size(events)));
        uint32_t n=0;
        for(const auto& e:events) {
            u32(e.count);u32(uint32_t(e.mode));f32(e.retention);u32(e.clear);u32(e.invalid);
            if(e.clear)mem.clear();
            for(uint32_t j=0;j<e.count;j++)mem.capture(stimulus(n++,e.invalid),e.mode,e.retention,dc);
            u32(uint32_t(mem.count()));u64(mem.end());u32(mem.version());
            const double begin=double(mem.begin()),end=double(mem.end());
            const double positions[]{
                -std::numeric_limits<double>::infinity(),-1.,begin-.25,begin,begin+.25,
                (begin+end)*.5,end-1.,end-.25,end,
                std::numeric_limits<double>::infinity(),std::numeric_limits<double>::quiet_NaN()
            };
            u32(uint32_t(std::size(positions)));
            for(double pos:positions){f64(pos);f32(mem.read(pos));}
            u32(40);
            for(float lookback:{-1.f,0.f,.25f,1.f,2.f})
                for(double span:{0.,31.75,mem.count()?double(mem.count()-1):0.,double(mem.count()+1)})
                    for(bool reverse:{false,true}){
                        f32(lookback);f64(span);u32(reverse);f64(mem.location(lookback,span,reverse));
                    }
        }
    }
}
static std::array<float,4> controls(int kind,int stage) {
    const std::array<std::array<float,4>,6> base{{
        {0,0,0,0},{1,1,1,1},{.42f,.3f,.5f,.65f},
        {.79f,.61f,.173f,.81f},{.1f,0,.72f,1},{1,1,.93f,1}
    }};
    auto xyzw=base[size_t(kind)];
    if(stage){xyzw[0]=1.f-xyzw[0];xyzw[1]=.05f+.8f*xyzw[1];xyzw[2]=1.f-xyzw[2];}
    return xyzw;
}
static void granular_cases() {
    u32(30);
    for(int rate:{8000,44100,48000,96000,192000})for(int kind=0;kind<6;kind++) {
        std::array<ld::AudioMemory,2> mem{ld::AudioMemory(float(rate)),ld::AudioMemory(float(rate))};
        const float dc=1.f-std::exp(-2.f*ld::pi*12.f/float(rate));
        uint32_t fill=kind==4?63u:uint32_t(mem[0].capacity());
        for(uint32_t n=0;n<fill;n++) {
            mem[0].capture(input(n),1,.5f,dc);
            mem[1].capture(-input(n+371),1,.5f,dc);
        }
        uint32_t seed=uint32_t(kind+1)*0x9e3779b9u ^ 65u*0x85ebca6bu ^ 3u;
        ld::GranularVoice voice;voice.seed(seed);
        const int frames=std::max(2048,rate/2);
        const float ratios[]{.125f,4.f,1.f,.7937005f,1.4983071f,.25f};
        float ratio=ratios[kind];
        u32(uint32_t(rate));u32(uint32_t(kind));u32(fill);u32(seed);u32(uint32_t(frames));f32(dc);f32(ratio);
        for(int frame=0;frame<frames;frame++) {
            int bank=frame>=frames/3?1:0;
            bool clear=frame==frames/2;
            if(clear)mem[bank].clear();
            const auto xyzw=controls(kind,frame>=frames*2/3);
            const bool reverse=(kind==3||kind==5) ^ (frame>=frames*3/4);
            float y=voice.sample(mem[bank],bank,float(rate),ratio,xyzw[0],xyzw[1],xyzw[2],xyzw[3],reverse);
            // Readers run before both banks capture the current frame.
            for(int b=0;b<2;b++)mem[b].capture((b?-1.f:1.f)*input(fill+uint32_t(frame)+uint32_t(b)*371u),kind==5?2:1,.73f,dc);
            const bool point=frame<128 || frame%127==0 || frame==frames-1 || clear
                || frame==frames/3 || frame==frames*2/3 || frame==frames*3/4;
            if(point) {
                u32(uint32_t(frame));f32(y);u32(uint32_t(voice.wait));u32(uint32_t(voice.bank));
                u32(voice.version);u32(voice.random);
                for(const auto& grain:voice.grains) {
                    f64(grain.pos);f64(grain.step);u32(uint32_t(grain.age));u32(uint32_t(grain.length));
                }
            }
        }
        u32(0xffffffffu);
    }
}
int main() {
    std::cout.write("LDMEM001",8);
    memory_cases();granular_cases();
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
    driver = output / "droid_memory_reference.cpp"
    executable = output / "droid_memory_reference"
    driver.write_text(DRIVER)
    flags = ["-std=c++17", "-O2", "-ffp-contract=off", "-Wall", "-Wextra", "-Werror"]
    subprocess.run([args.cxx, *flags, "-I", str(headers), str(driver), "-o", str(executable)], check=True)
    binary = subprocess.check_output([str(executable)])
    binary_path = output / "droid_memory_455a9a3.bin"
    binary_path.write_bytes(binary)
    metadata = {
        "source_commit": SOURCE_COMMIT,
        "source_hashes_sha256": SOURCE_HASHES,
        "compiler": run([args.cxx, "--version"]).splitlines()[0],
        "flags": flags,
        "fixture_sha256": hashlib.sha256(binary).hexdigest(),
        "sample_rates": [8000, 44100, 48000, 96000, 192000],
        "memory_cases": 5,
        "capture_events_each": 14,
        "granular_cases": 30,
        "granular_duration_seconds": 0.5,
        "granular_checkpoint_rule": "first 128 samples, every 127th sample, bank/clear/control/reverse changes, final sample",
        "observations": "Original AudioMemory capture/read/location and GranularVoice sample/public grain/PRNG state",
    }
    (output / "droid_memory_455a9a3.json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(f"Wrote {binary_path} ({len(binary)} bytes), SHA-256 {metadata['fixture_sha256']}")


if __name__ == "__main__":
    main()
