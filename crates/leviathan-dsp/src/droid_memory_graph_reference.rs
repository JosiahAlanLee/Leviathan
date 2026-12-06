// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! Full-voice observations from the actual pinned Droid Synth, included as
//! a test-only child of droid_graph so runtime internals need no observer API.

use super::*;
use crate::droid_memory::{capacity_for_rate, AudioMemory, CaptureMode};
use core::cell::Cell;
use leviathan_core::NUM_LANES;

struct FixtureHost {
    memories: [AudioMemory; 2],
    samples: [std::vec::Vec<f32>; 2],
    analyzer: ImprintAnalyzer,
    epoch: u64,
    reads: Cell<usize>,
}

impl FixtureHost {
    fn new(rate: f32) -> Self {
        let capacity = capacity_for_rate(rate);
        Self {
            memories: core::array::from_fn(|_| AudioMemory::new(capacity)),
            samples: core::array::from_fn(|_| std::vec![0.0; capacity]),
            analyzer: ImprintAnalyzer::new(),
            epoch: 0,
            reads: Cell::new(0),
        }
    }

    fn clear(&mut self, bank: usize) {
        self.memories[bank].clear();
        self.epoch += 1;
    }

    fn append(&mut self, bank: usize, input: f32, mode: CaptureMode, retention: f32, dc: f32) {
        self.memories[bank].capture(&mut self.samples[bank], input, mode, retention, dc);
    }
}

impl MemoryHost for FixtureHost {
    fn with_bank(
        &self,
        bank: usize,
        read: &mut dyn FnMut(MemoryView<'_>, &ImprintAnalyzer, u64) -> f32,
    ) -> f32 {
        self.reads.set(self.reads.get() + 1);
        read(
            self.memories[bank].view(&self.samples[bank]),
            &self.analyzer,
            self.epoch,
        )
    }

    fn capture_frame(&self, _: &[[f32; 2]; NUM_LANES], _: [f32; 2]) {
        panic!("a voice must not write capture memory before the remaining readers finish");
    }
}

struct Reader {
    bytes: &'static [u8],
    cursor: usize,
}

impl Reader {
    fn u32(&mut self) -> u32 {
        let value =
            u32::from_le_bytes(self.bytes[self.cursor..self.cursor + 4].try_into().unwrap());
        self.cursor += 4;
        value
    }

    fn f32(&mut self) -> f32 {
        f32::from_bits(self.u32())
    }

    fn array<const N: usize>(&mut self) -> [f32; N] {
        core::array::from_fn(|_| self.f32())
    }
}

#[test]
fn memory_voices_match_complete_cpp_graph_capture_and_clear_trajectories() {
    let bytes = include_bytes!("../tests/fixtures/droid_memory_graph_455a9a3.bin");
    assert_eq!(&bytes[..8], b"LDMG0001");
    let mut reader = Reader { bytes, cursor: 8 };
    assert_eq!(reader.u32(), 2);
    assert_eq!(reader.u32(), 257);
    let patterns: [[f32; 257]; 2] = [reader.array(), reader.array()];
    let cases = reader.u32();
    assert_eq!(cases, 24);
    let mut maximum_voice_error = 0.0_f32;
    let mut maximum_graph_error = 0.0_f32;
    let mut maximum_imprint_error = 0.0_f32;
    let mut maximum_envelope_error = 0.0_f32;
    for case in 0..cases {
        let source = match reader.u32() {
            7 => Source::Granular,
            8 => Source::Imprint,
            value => panic!("unexpected C++ memory source {value}"),
        };
        let shaper = Shaper::from_index(reader.u32() as usize);
        let filter = Filter::from_index(reader.u32() as usize);
        let rate = reader.u32() as f32;
        let _note = reader.u32();
        let frames = reader.u32();
        let note_off = reader.u32();
        let controls_change = reader.u32();
        let bank_change = reader.u32();
        let selected_clear = reader.u32();
        let reverse_change = reader.u32();
        let other_clear = reader.u32();
        let reverse = reader.u32() != 0;
        let mode = CaptureMode::from_index(reader.u32() as usize);
        let preload = reader.u32();
        let records = reader.u32();
        let hz = reader.f32();
        let level = reader.f32();
        let velocity = reader.f32();
        let dc = reader.f32();
        let retention = reader.f32();
        let initial = reader.array();
        let target = reader.array();
        let mut params = Params {
            source,
            xyzw: initial,
            shaper,
            filter,
            level,
            memory_bank: 0,
            reverse,
            ..Params::default()
        };
        let mut host = FixtureHost::new(rate);
        for frame in 0..preload {
            for bank in 0..2 {
                host.append(
                    bank,
                    patterns[bank][frame as usize % 257],
                    CaptureMode::Replace,
                    0.0,
                    dc,
                );
            }
        }
        let mut instrument = Instrument::default();
        let mut next = reader.u32();
        let mut recorded = 0;
        let mut energy = 0.0;
        for frame in 0..frames {
            if frame == controls_change {
                params.xyzw = target;
            }
            if frame == bank_change {
                params.memory_bank = 1;
            }
            if frame == selected_clear {
                host.clear(1);
            }
            if frame == reverse_change {
                params.reverse = !reverse;
            }
            if frame == other_clear {
                host.clear(0);
            }
            let sample = instrument.step_host(
                hz,
                rate,
                frame < note_off,
                (frame == 0).then_some(velocity),
                params,
                0.0,
                0.0,
                Some(&host),
                0,
            );
            energy += sample * sample;
            assert_eq!(host.reads.get(), frame as usize + 1);
            assert_eq!(instrument.part.clock(), frame + 1);
            if frame == next {
                let expected: [f32; 17] = reader.array();
                // C++ voice observations precede the stereo host but include
                // Droid's 0.10 part headroom. Rust uses its existing host gain.
                let error = (sample - expected[15] * 10.0).abs();
                maximum_voice_error = maximum_voice_error.max(error);
                assert!(
                    error < 2.0e-6,
                    "case {case} {source:?}/{shaper:?}/{filter:?} rate={rate} frame={frame}: \
                     voice {sample} vs {} ({error:e}), C++ source {}",
                    expected[15] * 10.0,
                    expected[0]
                );
                let error = (instrument.envelope() - expected[2]).abs();
                maximum_envelope_error = maximum_envelope_error.max(error);
                assert!(error < 1.2e-7, "case {case} frame={frame}: envelope");
                assert_eq!(instrument.voice.phase, expected[3]);
                assert_eq!(instrument.voice.mod_phase, expected[4]);
                assert!((instrument.part.g - expected[6]).abs() < 1.0e-5);
                assert_eq!(instrument.part.k, expected[7]);
                assert_eq!(instrument.part.controls(), expected[8..12]);
                for (actual, reference) in [
                    instrument.voice.graph.low,
                    instrument.voice.graph.dc,
                    instrument.voice.graph.band,
                ]
                .into_iter()
                .zip(expected[12..15].iter().copied())
                {
                    let error = (actual - reference).abs();
                    maximum_graph_error = maximum_graph_error.max(error);
                    assert!(
                        error < 1.0e-5,
                        "case {case} frame={frame}: graph state {error:e}"
                    );
                }
                let error = (instrument.part.imprint.sample(0.173, 0.01) - expected[16]).abs();
                maximum_imprint_error = maximum_imprint_error.max(error);
                assert!(
                    error < 5.0e-7,
                    "case {case} frame={frame}: shared imprint {error:e}"
                );
                if source == Source::Imprint {
                    let phase = wrap_turns(
                        instrument.voice.phase + 0.25 * (instrument.part.controls[2] - 0.5),
                    );
                    let source_sample = instrument.part.imprint.sample(phase, (hz / rate).min(0.2));
                    assert!(
                        (source_sample - expected[0]).abs() < 5.0e-7,
                        "case {case} frame={frame}: imprint source"
                    );
                }
                recorded += 1;
                if recorded < records {
                    next = reader.u32();
                }
            }
            // All voices see the previous capture head, including when X=0
            // reads the newest available memory. Writes happen afterward.
            for bank in 0..2 {
                host.append(
                    bank,
                    patterns[bank][(preload + frame) as usize % 257],
                    mode,
                    retention,
                    dc,
                );
            }
        }
        assert_eq!(recorded, records);
        assert!(energy > 1.0e-5, "case {case} unexpectedly silent");
    }
    assert_eq!(reader.cursor, bytes.len());
    std::println!(
        "complete memory source max errors: voice={maximum_voice_error:e}, \
         graph={maximum_graph_error:e}, imprint={maximum_imprint_error:e}, \
         envelope={maximum_envelope_error:e}"
    );
}
