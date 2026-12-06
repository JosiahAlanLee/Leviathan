#!/usr/bin/env python3
# SPDX-License-Identifier: BSD-3-Clause
# Copyright (c) 2026, Josiah Alan Lee
"""Observe complete pinned Droid Granular/Imprint voices and causal memory reads.

The instrumented Synth records actual source, graph, envelope, control and voice
values. Test-only setters supply direct XYZW controls and the same external
capture tap that the Rust fixture host receives. AudioMemory and Synth retain
their original equations and sample ordering. Instrumented and unmodified
builds must produce identical public-event stereo capture traces first.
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
                 "x", "y", "z", "w", "low", "dc", "band", "voice", "imprint_probe"]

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
static void memory_capture_graph(float source,float graph,float env,float phase,float mod,float aux,
                                 float g,float k,float x,float y,float z,float w,
                                 float low,float dc,float band,float imprint){
    latest={source,graph,env,phase,mod,aux,g,k,x,y,z,w,low,dc,band,0.f,imprint};
    observed=true;
}
static void memory_capture_voice(float voice){latest[15]=voice;}
#ifdef DROID_REFERENCE_ORIGINAL
#include "synth.hpp"
#else
#include "synth_memory_graph_reference.hpp"
#endif

template<class Values> static void values(const Values& v){
    std::cout<<'[';bool comma=false;
    for(auto x:v){if(comma)std::cout<<',';comma=true;std::cout<<x;}
    std::cout<<']';
}
static void setup(ld::Synth& synth,int source,int shape,int filter){
    synth.setScopeCollection(false);
    synth.event({0xc0,6,0});synth.event({0x100,9,source});
    synth.event({0x100,10,shape});synth.event({0x100,11,filter});
    synth.event({0x100,39,0});
}
static std::vector<float> public_trace(int source,int rate){
    auto synth=std::make_unique<ld::Synth>(float(rate));
    setup(*synth,source,source%4,(source+1)%4);
    // Part two's real FM output feeds both capture banks through the original
    // render loop. Part one reads the banks while they are being written.
    synth->event({0x100,38,1});synth->event({0x100,42,1});
    synth->event({0x101,38,2});synth->event({0x101,42,1});
    synth->event({0x91,48,100});synth->event({0x90,60,127});
    std::vector<float> stereo(8192);
    for(int frame=0;frame<4096;frame++){
        if(frame==701){synth->event({0xb0,16,107});synth->event({0xb0,17,21});}
        if(frame==997)synth->event({0x100,39,1});
        if(frame==1379)synth->event({0x111,0,0});
        if(frame==1627)synth->event({0x100,41,1});
        if(frame==1801)synth->event({0x110,0,0});
        if(frame==2304)synth->event({0x80,60,0});
        if(frame==2560)synth->event({0x81,48,0});
        synth->render(stereo.data()+2*frame,1);
    }
    return stereo;
}

#ifndef DROID_REFERENCE_ORIGINAL
static std::array<std::array<float,257>,2> patterns(){
    std::array<std::array<float,257>,2> result{};
    for(int i=0;i<257;i++){
        result[0][i]=.4f*ld::sn(i*3/257.f)+.22f*ld::sn(i*7/257.f+.125f)
                     +.15f*(i%5==0?1.f:-1.f)+.08f;
        result[1][i]=.35f*ld::sn(i*5/257.f+.4f)+.2f*ld::sn(i*11/257.f)
                     +.13f*(i%3==0?1.f:-1.f)-.04f;
    }
    return result;
}
static void voice_trace(int source,int rate,int variant){
    const int shape=variant,filter=3-variant;
    const int note=variant==3?127:variant==2?36:60;
    const int reverse=variant&1,mode=variant==2?0:variant&1?2:1;
    constexpr int frames=3072,change=701,bankChange=997,clear=1379,
                  reverseChange=1627,clearOther=1801,noteOff=2304;
    const int preload=rate/4+17;
    constexpr float retention=64.f/127.f;
    const std::array<std::array<float,4>,4> starts{{
        {32.f/127.f,45.f/127.f,64.f/127.f,64.f/127.f},
        {1.f,.8f,0.f,1.f},{.45f,1.f,.65f,.3f},{.75f,.6f,.2f,.5f},
    }};
    const auto controls=starts[variant];
    const std::array<float,4> target{.85f,.1f,.7f,.9f};
    const auto taps=patterns();
    auto synth=std::make_unique<ld::Synth>(float(rate));
    setup(*synth,source,shape,filter);
    synth->referenceParameter(41,reverse);
    synth->referenceControls(controls);
    for(int frame=0;frame<preload;frame++)for(int bank=0;bank<2;bank++)
        synth->referenceCapture(bank,taps[bank][frame%257],1,0.f);
    synth->event({0x90,note,127});
    std::cout<<"{\"source\":"<<source<<",\"shape\":"<<shape<<",\"filter\":"<<filter
        <<",\"sample_rate\":"<<rate<<",\"note\":"<<note<<",\"frames\":"<<frames
        <<",\"note_off\":"<<noteOff<<",\"control_change\":"<<change
        <<",\"bank_change\":"<<bankChange<<",\"clear\":"<<clear
        <<",\"reverse_change\":"<<reverseChange<<",\"clear_other\":"<<clearOther
        <<",\"reverse\":"<<reverse<<",\"capture_mode\":"<<mode<<",\"preload\":"<<preload
        <<",\"frequency\":"<<synth->referenceFrequency()<<",\"dc\":"<<synth->referenceDC()
        <<",\"retention\":"<<retention<<",\"gain\":0.7,\"velocity\":1,\"controls\":";
    values(controls);std::cout<<",\"target\":";values(target);
    std::cout<<",\"records\":[";bool comma=false;
    std::array<float,2> stereo{};
    for(int frame=0;frame<frames;frame++){
        if(frame==change)synth->referenceTarget(target);
        if(frame==bankChange)synth->referenceParameter(39,1);
        if(frame==clear)synth->event({0x111,0,0});
        if(frame==reverseChange)synth->referenceParameter(41,1-reverse);
        if(frame==clearOther)synth->event({0x110,0,0});
        if(frame==noteOff)synth->event({0x80,note,0});
        observed=false;synth->render(stereo.data(),1);
        if(!observed)std::exit(1);
        bool eventBoundary=false;
        for(int event:{change,bankChange,clear,reverseChange,clearOther,noteOff})
            eventBoundary|=frame>=event-1&&frame<=event+1;
        if(frame<64||(frame&31)==0||(frame&31)==31||eventBoundary){
            if(comma)std::cout<<',';comma=true;
            std::cout<<"{\"frame\":"<<frame<<",\"values\":";values(latest);std::cout<<'}';
        }
        // Match the source's reader-before-writer rule. The same external tap
        // is passed to AudioMemory in the Rust replay after step_host returns.
        for(int bank=0;bank<2;bank++)
            synth->referenceCapture(bank,taps[bank][(preload+frame)%257],mode,retention);
    }
    std::cout<<"]}";
}
#endif

int main(){
    std::cout<<std::setprecision(std::numeric_limits<float>::max_digits10)<<"{\"public_stereo\":[";
    bool comma=false;
    for(int source:{7,8})for(int rate:{44100,48000,96000}){
        if(comma)std::cout<<',';comma=true;values(public_trace(source,rate));
    }
    std::cout<<']';
#ifndef DROID_REFERENCE_ORIGINAL
    std::cout<<",\"patterns\":[";comma=false;
    for(const auto& p:patterns()){if(comma)std::cout<<',';comma=true;values(p);}
    std::cout<<"],\"voices\":[";comma=false;
    for(int source:{7,8})for(int rate:{44100,48000,96000})for(int variant=0;variant<4;variant++){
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
        "if(v.part==0)::memory_capture_graph(source,y,v.env,v.phase,v.mod,aux,p.g,p.k,x,b,z,w,"
        "v.graph.low,v.graph.dc,v.graph.band,p.imprint.sample(.173f,.01f));break;"))
    anchor = "                y+=v.stolen;v.stolen*=stealDecay;v.previous=y;"
    text = replace_once(text, anchor, anchor + "\n                if(v.part==0)::memory_capture_voice(y);")
    anchor = "    void panic(){"
    text = replace_once(text, anchor,
        "    void referenceControls(const std::array<float,4>& v){parts[0].target=v;parts[0].value=v;}\n"
        "    void referenceTarget(const std::array<float,4>& v){parts[0].target=v;}\n"
        "    void referenceParameter(int index,int value){parts[0].program.set(index,value);}\n"
        "    float referenceFrequency()const{return voices[0].freq;}\n"
        "    float referenceDC()const{return 1-std::exp(-twopi*12/sr);}\n"
        "    void referenceCapture(int bank,float input,int mode,float retention){memories[bank].capture(input,mode,retention,referenceDC());}\n"
        + anchor)
    output.mkdir(parents=True, exist_ok=True)
    (output / "synth_memory_graph_reference.hpp").write_text(text)
    driver = output / "droid_memory_graph_reference.cpp"
    driver.write_text(DRIVER)
    flags = ["-std=c++17", "-O2", "-fno-fast-math", "-ffp-contract=off"]
    observed = {}
    for name, definitions in [("original", ["-DDROID_REFERENCE_ORIGINAL"]), ("instrumented", [])]:
        executable = output / ("droid_memory_graph_" + name)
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
    fixture = bytearray(b"LDMG0001")
    patterns = observed["instrumented"]["patterns"]
    fixture.extend(struct.pack("<II", len(patterns), len(patterns[0])))
    for pattern in patterns:
        fixture.extend(struct.pack(f"<{len(pattern)}f", *pattern))
    fixture.extend(struct.pack("<I", len(voices)))
    for case in voices:
        records = case["records"]
        fixture.extend(struct.pack("<16I", case["source"], case["shape"], case["filter"],
                                   case["sample_rate"], case["note"], case["frames"],
                                   case["note_off"], case["control_change"], case["bank_change"],
                                   case["clear"], case["reverse_change"], case["clear_other"],
                                   case["reverse"], case["capture_mode"], case["preload"], len(records)))
        fixture.extend(struct.pack("<13f", case["frequency"], case["gain"], case["velocity"],
                                   case["dc"], case["retention"], *case["controls"], *case["target"]))
        for record in records:
            fixture.extend(struct.pack("<I17f", record["frame"], *record["values"]))
    path = output / "droid_memory_graph_455a9a3.bin"
    path.write_bytes(fixture)
    metadata = {
        "source_commit": SOURCE_COMMIT,
        "source_hashes": {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(cpp.glob("*.hpp"))},
        "compiler": subprocess.check_output([args.compiler, "--version"], text=True).splitlines()[0],
        "flags": flags,
        "fixture_sha256": hashlib.sha256(fixture).hexdigest(),
        "fixture_bytes": len(fixture),
        "trace_columns": TRACE_COLUMNS,
        "instrumentation_check": "Exact f32 stereo equality for six public-event 4096-frame dual-part full-Synth capture traces",
        "scope": "Two banks preloaded through original AudioMemory.capture; matching external capture taps append after every reader. XYZW targets change at frame 701; bank 0 changes to 1 at 997; selected bank clears at 1379; reverse toggles at 1627; other bank clears at 1801; note-off is at 2304. Voice includes Droid's 0.10 mix trim.",
        "voice_cases": len(voices),
        "frames_each": voices[0]["frames"],
        "checkpoints_each": len(voices[0]["records"]),
        "sample_rates": sorted({v["sample_rate"] for v in voices}),
        "voices": [{key: value for key, value in case.items() if key != "records"} for case in voices],
    }
    (output / "droid_memory_graph_455a9a3.json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(f"Wrote {path}: {len(voices)} cases, {len(fixture)} bytes; unmodified stereo matches")


if __name__ == "__main__":
    main()
