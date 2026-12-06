#!/usr/bin/env python3
# SPDX-License-Identifier: BSD-3-Clause
# Copyright (c) 2026, Josiah Alan Lee
"""Observe the actual Droid C++ engine without translating its oscillator DSP.

Source: JosiahAlanLee/Leviathan_Droid @455a9a300db925c5640ad34080f2a59b0a8a6970.
The generated header adds only an observer call and test-only control setters.
Full public-event render traces are checked against an unmodified build.
"""
from __future__ import annotations

import argparse
import csv
import hashlib
import json
from pathlib import Path
import struct
import subprocess

SOURCE_COMMIT = "455a9a300db925c5640ad34080f2a59b0a8a6970"
SOURCE_SYNTH_HASH = "7448dc6fb87686927f39ad837d8f49904c8866c8376003a45d8b549cb4bdf53a"

DRIVER = r'''
#include <array>
#include <cstdint>
#include <iomanip>
#include <iostream>
#include <limits>
#include <memory>
#include <string>
#include <vector>

struct Trace {
    float raw=0, env=0, phase=0, mod=0, aux=0, last=0;
};
static std::vector<Trace>* recording=nullptr;
static Trace latest{};
static bool observed=false;
static void reference_capture(float raw,float env,float phase,float mod,float aux,float last) {
    latest={raw,env,phase,mod,aux,last};observed=true;
    if(recording)recording->push_back(latest);
}
#ifdef DROID_REFERENCE_ORIGINAL
#include "synth.hpp"
#else
#include "synth_reference.hpp"
#endif

static void samples(const std::vector<float>& values) {
    std::cout<<'[';
    bool first=true;for(float v:values){if(!first)std::cout<<',';first=false;std::cout<<v;}
    std::cout<<']';
}
static std::vector<float> public_trace(int engine,int rate) {
    auto s=std::make_unique<ld::Synth>(float(rate));
    s->setScopeCollection(false);
    s->event({0xc0,engine,0});
    s->event({0xb0,16,73});s->event({0xb0,17,102});s->event({0xb0,7,89});
    s->event({0x90,60,110});
    std::vector<float> out(384);
    s->render(out.data(),32);
    s->event({0xe0,127,127});
    s->render(out.data()+64,32);
    s->event({0xb0,16,0});s->event({0xb0,17,0});
    s->render(out.data()+128,64);
    s->event({0x80,60,0});
    s->render(out.data()+256,64);
    return out;
}
int main() {
    std::cout<<std::setprecision(std::numeric_limits<float>::max_digits10);
    std::cout<<"{\"full_synth\":[";
    bool comma=false;
    for(int engine=0;engine<4;engine++)for(int rate:{44100,48000,96000}){
        if(comma)std::cout<<',';comma=true;
        std::cout<<"{\"engine\":"<<engine<<",\"sample_rate\":"<<rate<<",\"stereo\":";
        samples(public_trace(engine,rate));std::cout<<'}';
    }
    std::cout<<']';
#ifndef DROID_REFERENCE_ORIGINAL
    struct Case {const char* name;int rate,note;float x,y;};
    const std::array<Case,8> cases{{
        {"default_44100",44100,60,32.f/127.f,45.f/127.f},
        {"zero_48000",48000,69,0.f,0.f},
        {"moderate_48000",48000,69,.25f,.35f},
        {"strong_96000",96000,72,.75f,.65f},
        {"bass_48000",48000,0,.5f,.5f},
        {"fundamental_cap_44100",44100,127,1.f,1.f},
        {"partial_cap_48000",48000,120,1.f,.8f},
        {"partial_cap_96000",96000,127,.85f,1.f},
    }};
    std::cout<<",\"oscillators\":[";comma=false;
    for(int engine=0;engine<4;engine++)for(const auto& c:cases){
        auto s=std::make_unique<ld::Synth>(float(c.rate));
        s->setScopeCollection(false);
        s->event({0xc0,engine,0});
        s->referenceControls(0,{c.x,c.y,.5f,.5f});
        s->event({0x90,c.note,127});
        std::vector<Trace> trace;trace.reserve(32);recording=&trace;
        std::array<float,64> stereo{};s->render(stereo.data(),32);recording=nullptr;
        if(comma)std::cout<<',';comma=true;
        std::cout<<"{\"name\":\""<<c.name<<"\",\"engine\":"<<engine
            <<",\"sample_rate\":"<<c.rate<<",\"note\":"<<c.note
            <<",\"frequency_hz\":"<<s->referenceFrequency(0)
            <<",\"x\":"<<c.x<<",\"y\":"<<c.y<<",\"trace\":[";
        bool sep=false;for(const auto& t:trace){
            if(sep)std::cout<<',';sep=true;
            std::cout<<'['<<t.raw<<','<<t.env<<','<<t.phase<<','<<t.mod<<','<<t.aux<<','<<t.last<<']';
        }
        std::cout<<"]}";
    }
    std::cout<<"],\"envelopes\":[";comma=false;
    for(int rate:{44100,48000,96000}){
        auto s=std::make_unique<ld::Synth>(float(rate));
        s->setScopeCollection(false);s->event({0x90,60,127});
        std::array<float,2> stereo{};
        if(comma)std::cout<<',';comma=true;
        std::cout<<"{\"sample_rate\":"<<rate
            <<",\"attack_coefficient\":"<<(1.f-std::exp(-1.f/(.004f*float(rate))))
            <<",\"release_multiplier\":"<<std::exp(-1.f/(.085f*float(rate)))
            <<",\"gate_frames\":1024,\"attack\":[";
        const std::array<int,8> attacks{0,1,7,31,127,255,511,1023};
        size_t next=0;
        for(int frame=0;frame<1024;frame++){
            observed=false;s->render(stereo.data(),1);
            if(frame==attacks[next]){
                if(next)std::cout<<',';
                std::cout<<'['<<frame<<','<<latest.env<<']';++next;
            }
        }
        s->event({0x80,60,0});
        const std::array<int,12> releases{0,1,7,31,127,511,1023,
            int(.085*rate),int(.25*rate),int(.5*rate),int(.8*rate),int(.9*rate)};
        std::cout<<"],\"release\":[";next=0;int firstInactive=-1;
        for(int frame=0;frame<=releases.back();frame++){
            observed=false;s->render(stereo.data(),1);
            bool active=s->activeEngineCounts()[0]!=0;
            if(!active&&firstInactive<0)firstInactive=frame;
            if(frame==releases[next]){
                if(next)std::cout<<',';
                std::cout<<'['<<frame<<','<<(observed?latest.env:0)<<','<<(active?1:0)<<']';++next;
            }
        }
        std::cout<<"],\"first_inactive_release_frame\":"<<firstInactive<<'}';
    }
    std::cout<<']';
#endif
    std::cout<<"}\n";
}
'''


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True, help="Droid checkout at the pinned commit")
    parser.add_argument("--output", type=Path, required=True, help="Temporary output directory for fixtures and C++ observer builds")
    args = parser.parse_args()
    source = args.source.resolve()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    cpp = source / "app/src/main/cpp"
    original = (cpp / "synth.hpp").read_bytes()
    if hashlib.sha256(original).hexdigest() != SOURCE_SYNTH_HASH:
        raise SystemExit("synth.hpp does not match the pinned source; inspect before regenerating")
    commit = subprocess.check_output(["git", "-C", str(source), "rev-parse", "HEAD"], text=True).strip()
    if commit != SOURCE_COMMIT:
        raise SystemExit(f"Source commit differs: {commit}")
    if subprocess.run(["git", "-C", str(source), "diff", "--quiet", SOURCE_COMMIT,
                       "--", "app/src/main/cpp"], check=False).returncode:
        raise SystemExit("Droid native sources have local changes; use the pinned clean source")
    text = original.decode()
    anchor = "                y*=v.env*v.vel*p.gain*.10f"
    if text.count(anchor) != 1:
        raise SystemExit("Observer insertion point must be unique")
    text = text.replace(anchor,
        "                ::reference_capture(y,v.env,v.phase,v.mod,v.aux,v.last);\n" + anchor)
    anchor = "    void panic(){"
    if text.count(anchor) != 1:
        raise SystemExit("Test-access insertion point must be unique")
    text = text.replace(anchor,
        "    void referenceControls(int part,const std::array<float,4>& v){parts[part].target=v;parts[part].value=v;}\n"
        "    float referenceFrequency(int part)const{return voices[part*8].freq;}\n" + anchor)
    (output / "synth_reference.hpp").write_text(text)
    (output / "reference_driver.cpp").write_text(DRIVER)
    common = ["c++", "-std=c++17", "-O2", "-fno-fast-math", "-ffp-contract=off",
              "-I", str(cpp), "-I", str(output), str(output / "reference_driver.cpp")]
    data = {}
    for name, extra in [("original", ["-DDROID_REFERENCE_ORIGINAL"]), ("instrumented", [])]:
        exe = output / ("reference_" + name)
        subprocess.run(common + extra + ["-o", str(exe)], check=True)
        data[name] = json.loads(subprocess.check_output([str(exe)], text=True))
    if data["original"]["full_synth"] != data["instrumented"]["full_synth"]:
        raise SystemExit("Instrumentation changed public-event renderer output")
    fixtures = data["instrumented"]
    fixtures["provenance"] = {
        "source_repository": "https://github.com/JosiahAlanLee/Leviathan_Droid",
        "source_commit": SOURCE_COMMIT,
        "source_sha256": {str(p.relative_to(source)): hashlib.sha256(p.read_bytes()).hexdigest()
                          for p in sorted(cpp.glob("*.hpp"))},
        "compiler": subprocess.check_output(["c++", "--version"], text=True).splitlines()[0],
        "compile_flags": common[1:5],
        "trace_columns": ["raw", "envelope", "phase", "mod", "aux", "last"],
        "instrumentation_check": "Exact f32 output equality for 12 public-event full-Synth traces",
        "scope": "Raw oscillators use fixed X/Y by test-only setter; no DSP formula is translated",
    }
    (output / "droid_reference.json").write_text(json.dumps(fixtures, indent=2) + "\n")
    with (output / "droid_oscillators_reference.csv").open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["case", "engine", "sample_rate", "note", "frequency_hz", "x", "y", "frame",
                         "raw", "envelope", "phase", "mod", "aux", "last"])
        for index, case in enumerate(fixtures["oscillators"]):
            for frame, row in enumerate(case["trace"]):
                writer.writerow([index, case["engine"], case["sample_rate"], case["note"],
                                 case["frequency_hz"], case["x"], case["y"], frame, *row])
    # Compact architecture-independent oscillator data for include_bytes! tests.
    # Header: magic[8], LE u32 case_count, LE u32 trace_len.
    # Case: LE u32 engine,rate,note; LE f32 frequency,x,y; then trace_len x 6 f32.
    with (output / "droid_oscillators_reference.bin").open("wb") as stream:
        stream.write(b"LDREF001")
        stream.write(struct.pack("<II", len(fixtures["oscillators"]), 32))
        for case in fixtures["oscillators"]:
            stream.write(struct.pack("<IIIfff", case["engine"], case["sample_rate"], case["note"],
                                     case["frequency_hz"], case["x"], case["y"]))
            assert len(case["trace"]) == 32
            for row in case["trace"]:
                stream.write(struct.pack("<6f", *row))
    print(json.dumps({"oscillator_cases": len(fixtures["oscillators"]), "samples_per_case": 32,
        "envelope_cases": len(fixtures["envelopes"]), "full_synth_cases": len(fixtures["full_synth"]),
        "instrumented_matches_unmodified": True,
        "binary_bytes": (output / "droid_oscillators_reference.bin").stat().st_size}))


if __name__ == "__main__":
    main()
