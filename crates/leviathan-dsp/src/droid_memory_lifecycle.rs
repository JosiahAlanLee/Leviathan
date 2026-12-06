// SPDX-License-Identifier: BSD-3-Clause
//! Regression checks for state shared by simultaneous Droid memory voices.
use super::*;
use crate::droid_memory::{AudioMemory, CaptureMode};
use core::cell::{Cell, RefCell};
use leviathan_core::NUM_LANES;

struct TestBanks {
    memories: RefCell<[AudioMemory; 2]>,
    pcm: [[f32; 512]; 2],
    analyzer: ImprintAnalyzer,
    epoch: Cell<u64>,
    last_bank: Cell<usize>,
}

impl TestBanks {
    fn new() -> Self {
        let mut memories = [AudioMemory::new(512), AudioMemory::new(512)];
        let mut pcm = [[0.0; 512]; 2];
        for bank in 0..2 {
            for index in 0..512 {
                let input = if bank == 0 {
                    0.4 * (TAU * index as f32 / 32.0).sin()
                } else {
                    index as f32 / 512.0 - 0.5
                };
                memories[bank].capture(&mut pcm[bank], input, CaptureMode::Replace, 0.0, 0.0);
            }
        }
        Self {
            memories: RefCell::new(memories),
            pcm,
            analyzer: ImprintAnalyzer::new(),
            epoch: Cell::new(0),
            last_bank: Cell::new(usize::MAX),
        }
    }

    fn clear(&self, bank: usize) {
        self.memories.borrow_mut()[bank].clear();
        self.epoch.set(self.epoch.get() + 1);
    }
}

impl MemoryHost for TestBanks {
    fn with_bank(
        &self,
        bank: usize,
        read: &mut dyn FnMut(MemoryView<'_>, &ImprintAnalyzer, u64) -> f32,
    ) -> f32 {
        self.last_bank.set(bank);
        let memories = self.memories.borrow();
        let view = memories
            .get(bank)
            .map_or_else(MemoryView::empty, |memory| memory.view(&self.pcm[bank]));
        read(view, &self.analyzer, self.epoch.get())
    }
    fn capture_frame(&self, _: &[[f32; 2]; NUM_LANES], _: [f32; 2]) {}
}

#[test]
fn clearing_any_bank_invalidates_shared_imprint_before_the_next_analysis_tick() {
    let host = TestBanks::new();
    let params = Params {
        source: Source::Imprint,
        xyzw: [0.0, 0.5, 0.5, 0.0],
        ..Default::default()
    };
    let mut instrument = Instrument::default();
    for frame in 0..400 {
        instrument.step_host(
            220.0,
            48_000.0,
            true,
            (frame == 0).then_some(1.0),
            params,
            0.0,
            0.0,
            Some(&host),
            0,
        );
    }
    let energy = |part: &Part| {
        (0..32)
            .map(|index| part.imprint.sample(index as f32 / 32.0, 0.01).abs())
            .sum::<f32>()
    };
    assert!(energy(&instrument.part) > 0.1);
    let note_age = instrument.part.note_age;
    // The cleared bank is NOT the read bank. The C++ clear event invalidates
    // every part's imprint, even between the regular 256-sample analyses.
    host.clear(1);
    instrument.step_host(
        220.0,
        48_000.0,
        true,
        None,
        params,
        0.0,
        0.0,
        Some(&host),
        0,
    );
    assert_eq!(instrument.part.clock(), 401);
    assert_eq!(energy(&instrument.part), 0.0);
    assert_eq!(instrument.part.note_age, note_age);
    for _ in 401..768 {
        instrument.step_host(
            220.0,
            48_000.0,
            true,
            None,
            params,
            0.0,
            0.0,
            Some(&host),
            0,
        );
    }
    assert!(
        energy(&instrument.part) > 0.1,
        "uncleared read bank is analyzed again on its normal clock"
    );
    instrument.step(220.0, 48_000.0, true, None, params, 0.0, 0.0);
    assert_eq!(
        energy(&instrument.part),
        0.0,
        "removing the host must not retain a stale source spectrum"
    );
    let invalid = Params {
        memory_bank: u8::MAX,
        ..params
    };
    instrument.step_host(
        220.0,
        48_000.0,
        true,
        None,
        invalid,
        0.0,
        0.0,
        Some(&host),
        0,
    );
    assert_eq!(
        host.last_bank.get(),
        crate::droid_memory_bank::BANKS - 1,
        "sanitize the bank before borrowing host storage"
    );
}

#[test]
fn overlapping_granular_notes_follow_the_shared_live_bank_and_direction() {
    let host = TestBanks::new();
    let retired = Params {
        source: Source::Granular,
        memory_bank: 0,
        reverse: false,
        ..Default::default()
    };
    let current = Params {
        memory_bank: 1,
        reverse: true,
        ..retired
    };
    let mut part = Part::default();
    part.note_on(3);
    let mut old = Voice::default();
    let mut live = Voice::default();
    let mut energy = 0.0;
    for frame in 0..512 {
        part.advance_host(current, 48_000.0, true, Some(&host));
        let trigger = (frame == 0).then_some(1.0);
        let a = old.step_host(
            &part,
            261.625_58,
            48_000.0,
            true,
            trigger,
            retired,
            0.0,
            0.0,
            Some(&host),
        );
        assert_eq!(
            host.last_bank.get(),
            1,
            "retired note must read the shared part's current bank"
        );
        let b = live.step_host(
            &part,
            261.625_58,
            48_000.0,
            true,
            trigger,
            current,
            0.0,
            0.0,
            Some(&host),
        );
        assert_eq!(
            a, b,
            "bank and direction must not come from the retired macro snapshot"
        );
        energy += a.abs();
    }
    assert!(energy > 0.1);
    // Once an engine change gives the tail its own saved part, its last
    // parameters and source identity continue independently.
    let mut saved = part.clone();
    saved.advance_host(retired, 48_000.0, true, Some(&host));
    old.step_host(
        &saved,
        261.625_58,
        48_000.0,
        false,
        None,
        retired,
        0.0,
        0.0,
        Some(&host),
    );
    assert_eq!(host.last_bank.get(), 0);
    assert_eq!(part.memory_bank, 1);
    assert!(part.reverse);
}
