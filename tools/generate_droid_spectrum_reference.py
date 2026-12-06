#!/usr/bin/env python3
# SPDX-License-Identifier: BSD-3-Clause
# Copyright (c) 2026, Josiah Alan Lee
"""Observe the actual pinned Droid neural/recurrent C++ headers.

No decoder, recurrent update, interpolation or harmonic-rendering equation is
transcribed into this generator. The driver calls the original public methods
and reads their public state. C++ is needed only to regenerate the fixtures.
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
    "neural.hpp": "4fbb4b4b9410e7cf988859017a497c6a59cc7fda15e5eb159f9568769326d0a1",
    "neural_weights.hpp": "6e89d651b02bbc0cb7159b8a8c24c180bea720ec05faad19d0de0e06f8588c47",
    "recurrent.hpp": "fb2cbe91635515cdd043ac034f914dbd26442106d625c769c83ce6aea6212927",
    "program.hpp": "e230df37e680065ac71c171d7ab5d5661f577c32c7febfb524df26b5ad2e49dd",
}

DRIVER = r'''
#include "neural.hpp"
#include "recurrent.hpp"
#include <iomanip>
#include <iostream>
#include <limits>
#include <vector>

template<size_t N> static void array(const std::array<float,N>& values) {
    std::cout << '[';
    for(size_t i=0;i<N;i++){if(i)std::cout<<',';std::cout<<values[i];}
    std::cout << ']';
}
int main() {
    std::cout<<std::setprecision(std::numeric_limits<double>::max_digits10);
    ld::SpectralDecoder decoder;
    const std::array<float,4> initial=ld::Program{}.target();
    const std::array<float,4> other{.9f,.1f,.75f,.2f};
    std::cout<<"{\"factory_weights\":";array(ld::factoryWeights);
    std::cout<<",\"recurrent_weights\":";array(ld::recurrentWeights);
    std::cout<<",\"decoders\":[";
    std::vector<std::array<float,4>> controls{initial,{0,0,0,0},{1,1,1,1},{.5f,.5f,.5f,.5f}};
    for(int i=0;i<4;i++){std::array<float,4> x{.5f,.5f,.5f,.5f};x[i]=1;controls.push_back(x);}
    for(int i=0;i<16;i++)controls.push_back({float(i&1),float((i>>1)&1),float((i>>2)&1),float((i>>3)&1)});
    uint32_t seed=0x631ab7d9u;
    for(int i=0;i<64;i++){
        std::array<float,4> x{};
        for(float &v:x){seed^=seed<<13;seed^=seed>>17;seed^=seed<<5;v=float(seed&0xffffu)/65535.f;}
        controls.push_back(x);
    }
    controls.push_back({-1.f,2.f,.25f,.75f});
    bool comma=false;
    for(const auto& x:controls){
        if(comma)std::cout<<',';
        comma=true;
        std::cout<<"{\"latent\":";array(x);
        std::cout<<",\"spectrum\":";array(decoder.decode(x));std::cout<<'}';
    }
    std::cout<<"],\"spectral_traces\":[";comma=false;
    for(float inc:{0.f,.01f,.04f,.055f,.12f,.2f,.4f,.44f,.48f}){
        if(comma)std::cout<<',';
        comma=true;
        ld::NeuralState state;
        std::cout<<"{\"increment\":"<<inc<<",\"frames\":[";
        for(int frame=0;frame<128;frame++){
            if(frame)std::cout<<',';
            bool target=frame==1||frame==17||frame==49||frame==89;
            ld::Spectrum next{};float wet=0;
            if(target){
                if(frame==1){next=decoder.decode(initial);wet=.75f;}
                if(frame==17){next=decoder.decode(other);wet=1.f;}
                if(frame==49){next={};wet=0;}
                if(frame==89){next=decoder.decode(initial);wet=.4f;}
                state.target(next,wet);
            }
            state.advance();
            float phase=float((frame*17)%257)/257.f;
            std::cout<<"{\"target\":"<<(target?"true":"false");
            if(target){std::cout<<",\"next\":";array(next);std::cout<<",\"wet\":"<<wet;}
            std::cout<<",\"phase\":"<<phase<<",\"value\":";array(state.value);
            std::cout<<",\"mix\":"<<state.mix<<",\"mix_step\":"<<state.mixStep
                     <<",\"remaining\":"<<state.remaining<<",\"active\":"<<(state.active?1:0)
                     <<",\"sample\":"<<state.sample(phase,inc)<<'}';
        }
        std::cout<<"]}";
    }
    std::cout<<"],\"recurrent_traces\":[";comma=false;
    for(int rate:{8000,44100,48000,96000,192000}){
        if(comma)std::cout<<',';
        comma=true;
        ld::RecurrentState state;
        std::cout<<"{\"sample_rate\":"<<rate<<",\"checkpoints\":[";
        for(int point=0;point<64;point++){
            if(point)std::cout<<',';
            const auto& x=controls[(point/8)%controls.size()];
            int frames=(point%4==0?16:point%4==1?32:point%4==2?64:80);
            double seconds=double(frames)/double(rate);
            float depth=point%3==0?0.f:point%3==1?.5f:1.f;
            bool reset=point==48;
            if(reset)state.reset();
            std::array<float,4> out{};
            for(int repeat=0;repeat<64;repeat++)out=state.advance(x,seconds,depth);
            std::cout<<"{\"repeat\":64,\"reset\":"<<(reset?1:0)<<",\"latent\":";array(x);
            std::cout<<",\"seconds\":"<<seconds<<",\"depth\":"<<depth<<",\"output\":";array(out);
            std::cout<<",\"state\":";array(state.state);
            std::cout<<",\"elapsed\":"<<state.elapsed<<'}';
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
    driver = output / "droid_spectrum_reference.cpp"
    executable = output / "droid_spectrum_reference"
    driver.write_text(DRIVER)
    flags = ["-std=c++17", "-O2", "-ffp-contract=off", "-Wall", "-Wextra", "-Werror"]
    subprocess.run([args.cxx, *flags, "-I", str(headers), str(driver), "-o", str(executable)], check=True)
    reference = json.loads(run([str(executable)]))
    binary = bytearray(b"LDSPC001")

    def u32(value: int) -> None:
        binary.extend(struct.pack("<I", value))

    def f32(*values: float) -> None:
        binary.extend(struct.pack("<" + "f" * len(values), *values))

    def f64(value: float) -> None:
        binary.extend(struct.pack("<d", value))

    f32(*reference["factory_weights"])
    f32(*reference["recurrent_weights"])
    u32(len(reference["decoders"]))
    for case in reference["decoders"]:
        f32(*case["latent"], *case["spectrum"])
    u32(len(reference["spectral_traces"]))
    for case in reference["spectral_traces"]:
        f32(case["increment"])
        u32(len(case["frames"]))
        for frame in case["frames"]:
            u32(int(frame["target"]))
            if frame["target"]:
                f32(*frame["next"], frame["wet"])
            f32(frame["phase"], *frame["value"], frame["mix"], frame["mix_step"])
            u32(frame["remaining"])
            u32(frame["active"])
            f32(frame["sample"])
    u32(len(reference["recurrent_traces"]))
    for case in reference["recurrent_traces"]:
        u32(case["sample_rate"])
        u32(len(case["checkpoints"]))
        for point in case["checkpoints"]:
            u32(point["repeat"])
            u32(point["reset"])
            f32(*point["latent"])
            f64(point["seconds"])
            f32(point["depth"], *point["output"], *point["state"])
            f64(point["elapsed"])
    binary_path = output / "droid_spectrum_455a9a3.bin"
    binary_path.write_bytes(binary)
    metadata = {
        "source_commit": SOURCE_COMMIT,
        "source_hashes_sha256": SOURCE_HASHES,
        "compiler": run([args.cxx, "--version"]).splitlines()[0],
        "flags": flags,
        "fixture_sha256": hashlib.sha256(binary).hexdigest(),
        "decoder_cases": len(reference["decoders"]),
        "spectral_traces": len(reference["spectral_traces"]),
        "spectral_frames_each": 128,
        "recurrent_sample_rates": [x["sample_rate"] for x in reference["recurrent_traces"]],
        "recurrent_checkpoints_each": 64,
        "recurrent_advances_per_checkpoint": 64,
        "default_latent": reference["decoders"][0]["latent"],
        "default_spectrum": reference["decoders"][0]["spectrum"],
    }
    (output / "droid_spectrum_455a9a3.json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(f"Wrote {binary_path} ({len(binary)} bytes), SHA-256 {metadata['fixture_sha256']}")


if __name__ == "__main__":
    main()
