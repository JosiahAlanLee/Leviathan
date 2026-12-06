// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! Borrowed access to the host's Droid capture banks. PCM storage and the
//! imprint analysis table are allocated before audio rendering starts.

use crate::droid_imprint::ImprintAnalyzer;
use crate::droid_memory::{CaptureMode, MemoryView};
use leviathan_core::NUM_LANES;

pub const BANKS: usize = NUM_LANES;

/// All lane taps are the final stereo source after Sweep/Splice and modular
/// returns, before the effect strip, EQ/Drive, faders, mute and pan. Capture averages the two channels;
/// routing never changes the original stereo signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureSource {
    Lane(u8),
    PatchAux,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BankSettings {
    pub mode: CaptureMode,
    pub source: CaptureSource,
    pub retention: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub banks: [BankSettings; BANKS],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            banks: core::array::from_fn(|index| BankSettings {
                mode: CaptureMode::Off,
                source: CaptureSource::Lane(index as u8),
                retention: 64.0 / 127.0,
            }),
        }
    }
}

impl Settings {
    pub fn is_valid(&self) -> bool {
        self.banks.iter().all(|bank| {
            let source_valid = match bank.source {
                CaptureSource::Lane(lane) => usize::from(lane) < NUM_LANES,
                CaptureSource::PatchAux => true,
            };
            source_valid && bank.retention.is_finite() && (0.0..=1.0).contains(&bank.retention)
        })
    }
}

/// Synchronous, allocation-free access. The host borrows its memory only for
/// the duration of `read`; no slices escape a mutable capture operation.
/// The epoch changes whenever any bank is explicitly cleared, matching the
/// source's immediate invalidation of all shared imprint spectra.
pub trait Host {
    fn with_bank(
        &self,
        bank: usize,
        read: &mut dyn FnMut(MemoryView<'_>, &ImprintAnalyzer, u64) -> f32,
    ) -> f32;

    /// Called once per rendered sample, after every tracker and graph reader.
    fn capture_frame(&self, lanes: &[[f32; 2]; NUM_LANES], aux: [f32; 2]);
}
