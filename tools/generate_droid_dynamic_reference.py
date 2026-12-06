#!/usr/bin/env python3
# SPDX-License-Identifier: BSD-3-Clause
# Copyright (c) 2026, Josiah Alan Lee
"""Observe complete Droid dynamic-source voice order in the pinned synth.hpp.

An observer records the actual graph input, graph output, controls, clocks and
post-envelope voice output. Test-only setters initialize direct X/Y/Z/W and
subsequent targets without importing Droid's macro-routing UI. Before recording,
12 public-event stereo traces must match an unmodified source build exactly.
No oscillator, envelope, shaper, filter or learned-model equation is translated.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess

SOURCE_COMMIT = "455a9a300db925c5640ad34080f2a59b0a8a6970"
SOURCE_SYNTH_HASH = "7448dc6fb87686927f39ad837d8f49904c8866c8376003a45d8b549cb4bdf53a"
TRACE_COLUMNS = ["source", "graph", "envelope", "phase", "mod_phase", "aux", "g", "k",
                 "x", "y", "z", "w", "neural_mix", "low", "dc", "band", "voice"]

DRIVER = r'''
#include <array>
#include <cstdint>
#include <iomanip>
#include <iostream>
#include <limits>
#include <memory>
#include <vector>

static std::array<float,17> latest{};
static bool observed=false;
static void dynamic_capture_graph(float source,float graph,float env,float phase,float mod,float aux,
                                  float g,float k,float x,float y,float z,float w,float mix,
                                  float low,float dc,float band){
    latest={source,graph,env,phase,mod,aux,g,k,x,y,z,w,mix,low,dc,band,0.f};
    observed=true;
}
static void dynamic_capture_voice(float voice){latest[16]=voice;}
#ifdef DROID_REFERENCE_ORIGINAL
#include "synth.hpp"
#else
#include "synth_dynamic_reference.hpp"
#endif

template<class Values> static void values(const Values& v){
    std::cout<<'[';bool comma=false;
    for(auto x:v){if(comma)std::cout<<',';comma=true;std::cout<<x;}
    std::cout<<']';
}
static void setup(ld::Synth& synth,int source,int shape,int filter,int depth){
    synth.setScopeCollection(false);
    synth.event({0xc0,6,0});synth.event({0x100,9,source});
    synth.event({0x100,10,shape});synth.event({0x100,11,filter});
    synth.event({0x100,36,127});synth.event({0x100,43,depth});
}
static std::vector<float> public_trace(int source,int rate){
    auto synth=std::make_unique<ld::Synth>(float(rate));
    setup(*synth,source,source%4,(source+1)%4,96);
    synth->event({0x90,60,127});
    std::vector<float> stereo(4096);
    synth->render(stereo.data(),701);
    synth->event({0xb0,16,107});synth->event({0xb0,17,21});
    synth->render(stereo.data()+1402,835);
    synth->event({0x80,60,0});
    synth->render(stereo.data()+3072,512);
    return stereo;
}

#ifndef DROID_REFERENCE_ORIGINAL
static void voice_trace(int source,int rate,int variant){
    const int shape=variant,filter=variant,note=variant==3?127:60;
    const int depth=variant==0?96:127;
    constexpr int frames=2048,change=701,depthChange=1109,noteOff=1536,mixOff=1793;
    const std::array<std::array<float,4>,4> starts{{
        {32.f/127.f,45.f/127.f,64.f/127.f,64.f/127.f},
        {1.f,.8f,0.f,1.f},
        {.45f,1.f,.65f,.3f},
        {.75f,.6f,.2f,.5f},
    }};
    const auto controls=starts[variant];
    const std::array<float,4> target{.85f,.1f,.7f,.9f};
    auto synth=std::make_unique<ld::Synth>(float(rate));
    setup(*synth,source,shape,filter,depth);
    synth->referenceControls(0,controls);
    synth->event({0x90,note,127});
    std::cout<<"{\"source\":"<<source<<",\"shape\":"<<shape<<",\"filter\":"<<filter
        <<",\"sample_rate\":"<<rate<<",\"note\":"<<note<<",\"frames\":"<<frames
        <<",\"note_off\":"<<noteOff<<",\"control_change\":"<<change
        <<",\"mix_off\":"<<mixOff<<",\"depth_change\":"<<depthChange
        <<",\"frequency\":"<<synth->referenceFrequency(0)
        <<",\"gain\":0.7,\"velocity\":1,\"mix\":1,\"depth\":"<<float(depth)/127.f
        <<",\"controls\":";values(controls);std::cout<<",\"target\":";values(target);
    std::cout<<",\"records\":[";bool comma=false;
    std::array<float,2> stereo{};
    for(int frame=0;frame<frames;frame++){
        if(frame==change)synth->referenceTarget(0,target);
        if(frame==depthChange)synth->referenceDepth(0,127);
        if(frame==noteOff)synth->event({0x80,note,0});
        if(frame==mixOff)synth->referenceMix(0,0);
        observed=false;synth->render(stereo.data(),1);
        if(!observed)std::exit(1);
        const bool eventBoundary=frame==change-1||frame==change||frame==change+1
            ||frame==depthChange-1||frame==depthChange||frame==depthChange+1
            ||frame==mixOff-1||frame==mixOff||frame==mixOff+1;
        if(frame<64||(frame&31)==0||(frame&31)==31||eventBoundary){
            if(comma)std::cout<<',';comma=true;
            std::cout<<"{\"frame\":"<<frame<<",\"values\":";values(latest);std::cout<<'}';
        }
    }
    std::cout<<"]}";
}
#endif

int main(){
    std::cout<<std::setprecision(std::numeric_limits<float>::max_digits10)<<"{\"public_stereo\":[";
    bool comma=false;
    for(int source:{4,5,6,9})for(int rate:{44100,48000,96000}){
        if(comma)std::cout<<',';comma=true;values(public_trace(source,rate));
    }
    std::cout<<']';
#ifndef DROID_REFERENCE_ORIGINAL
    std::cout<<",\"voices\":[";comma=false;
    for(int source:{4,5,6,9})for(int rate:{44100,48000,96000})for(int variant=0;variant<4;variant++){
        if(comma)std::cout<<',';comma=true;voice_trace(source,rate,variant);
    }
    std::cout<<']';
#endif
    std::cout<<"}\n";
}
'''


def replace_once(text: str, anchor: str, replacement: str) -> str:
    if text.count(anchor) != 1:
        raise SystemExit(f"Observer anchor is not unique: {anchor!r}")
    return text.replace(anchor, replacement)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--compiler", default="c++")
    args = parser.parse_args()
    source = args.source.resolve()
    output = args.output.resolve()
    cpp = source / "app/src/main/cpp"
    original = (cpp / "synth.hpp").read_bytes()
    if hashlib.sha256(original).hexdigest() != SOURCE_SYNTH_HASH:
        raise SystemExit("synth.hpp does not match the pinned source")
    commit = subprocess.check_output(["git", "-C", str(source), "rev-parse", "HEAD"], text=True).strip()
    if commit != SOURCE_COMMIT:
        raise SystemExit(f"Source commit differs: {commit}")
    if subprocess.run(["git", "-C", str(source), "diff", "--quiet", SOURCE_COMMIT,
                       "--", "app/src/main/cpp"], check=False).returncode:
        raise SystemExit("Droid native sources have local changes; use the pinned clean source")
    text = original.decode()
    anchor = "                    y=v.graph.process(source,aux,p.program.v[10],p.program.v[11],b,p.g,p.k,dcCoef);break;"
    text = replace_once(text, anchor, anchor.replace("break;",
        "::dynamic_capture_graph(source,y,v.env,v.phase,v.mod,aux,p.g,p.k,x,b,z,w,p.neural.mix,"
        "v.graph.low,v.graph.dc,v.graph.band);break;"))
    anchor = "                y+=v.stolen;v.stolen*=stealDecay;v.previous=y;"
    text = replace_once(text, anchor, anchor + "\n                ::dynamic_capture_voice(y);")
    anchor = "    void panic(){"
    text = replace_once(text, anchor,
        "    void referenceControls(int part,const std::array<float,4>& v){parts[part].target=v;parts[part].value=v;}\n"
        "    void referenceTarget(int part,const std::array<float,4>& v){parts[part].target=v;}\n"
        "    void referenceMix(int part,int mix){parts[part].program.set(36,mix);}\n"
        "    void referenceDepth(int part,int depth){parts[part].program.set(43,depth);}\n"
        "    float referenceFrequency(int part)const{return voices[part*8].freq;}\n" + anchor)
    output.mkdir(parents=True, exist_ok=True)
    (output / "synth_dynamic_reference.hpp").write_text(text)
    driver = output / "droid_dynamic_reference.cpp"
    driver.write_text(DRIVER)
    flags = ["-std=c++17", "-O2", "-fno-fast-math", "-ffp-contract=off"]
    observed = {}
    for name, definitions in [("original", ["-DDROID_REFERENCE_ORIGINAL"]), ("instrumented", [])]:
        executable = output / ("droid_dynamic_" + name)
        subprocess.run([args.compiler, *flags, *definitions, "-I", str(cpp), "-I", str(output),
                        str(driver), "-o", str(executable)], check=True)
        observed[name] = json.loads(subprocess.check_output([str(executable)], text=True))
    original_stereo = observed["original"]["public_stereo"]
    instrumented_stereo = observed["instrumented"]["public_stereo"]
    if len(original_stereo) != len(instrumented_stereo) or any(
        len(a) != len(b) or struct.pack(f"<{len(a)}f", *a) != struct.pack(f"<{len(b)}f", *b)
        for a, b in zip(original_stereo, instrumented_stereo)
    ):
        raise SystemExit("Instrumentation changed public-event stereo output")
    voices = observed["instrumented"]["voices"]
    fixture = bytearray(b"LDDY0001")
    fixture.extend(struct.pack("<I", len(voices)))
    for case in voices:
        records = case["records"]
        fixture.extend(struct.pack("<11I", case["source"], case["shape"], case["filter"],
                                   case["sample_rate"], case["note"], case["frames"],
                                   case["note_off"], case["control_change"], case["mix_off"],
                                   case["depth_change"], len(records)))
        fixture.extend(struct.pack("<13f", case["frequency"], case["gain"], case["velocity"],
                                   case["mix"], case["depth"], *case["controls"], *case["target"]))
        for record in records:
            fixture.extend(struct.pack("<I17f", record["frame"], *record["values"]))
    path = output / "droid_dynamic_455a9a3.bin"
    path.write_bytes(fixture)
    metadata = {
        "source_commit": SOURCE_COMMIT,
        "source_hashes": {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(cpp.glob("*.hpp"))},
        "compiler": subprocess.check_output([args.compiler, "--version"], text=True).splitlines()[0],
        "flags": flags,
        "fixture_sha256": hashlib.sha256(fixture).hexdigest(),
        "fixture_bytes": len(fixture),
        "trace_columns": TRACE_COLUMNS,
        "instrumentation_check": "Exact f32 stereo equality for 12 public-event 2048-frame full-Synth traces",
        "scope": "Direct initial X/Y/Z/W; targets slew after frame 701; depth becomes 127 at 1109; note-off 1536; neural mix becomes zero at 1793. Voice includes Droid's 0.10 mix trim.",
        "voices": [{key: value for key, value in case.items() if key != "records"} | {
            "recorded_frames": [record["frame"] for record in case["records"]]
        } for case in voices],
    }
    (output / "droid_dynamic_reference.json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(f"Wrote {path}: {len(voices)} cases, {len(fixture)} bytes; unmodified stereo matches")


if __name__ == "__main__":
    main()
