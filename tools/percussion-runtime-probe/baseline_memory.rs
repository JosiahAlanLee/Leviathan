// SPDX-License-Identifier: BSD-3-Clause
//! Build against the selected baseline commit in a disposable source archive.
use leviathan_dsp::patchbay::{PatchGraph, PatchState, MAX_SEANCE_SLOTS};
use leviathan_dsp::sampler::SampleBank;
use leviathan_dsp::seance::SeanceRow;
use leviathan_dsp::{ReleaseTails, SynthRack};
fn main() {
    println!("type,bytes");
    for (name, bytes) in [
        ("SynthRack", std::mem::size_of::<SynthRack>()),
        ("ReleaseTails", std::mem::size_of::<ReleaseTails>()),
        ("PatchState", std::mem::size_of::<PatchState>()),
        ("PatchGraph", std::mem::size_of::<PatchGraph>()),
        ("SampleBank", std::mem::size_of::<SampleBank>()),
        ("SeanceRow", std::mem::size_of::<SeanceRow>()),
        ("PatchHostRequiredSeanceRows", std::mem::size_of::<SeanceRow>() * MAX_SEANCE_SLOTS * 2),
    ] { println!("{name},{bytes}"); }
}
