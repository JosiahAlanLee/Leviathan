// SPDX-License-Identifier: BSD-3-Clause
//! Hosting for third-party audio plugins.
//!
//! A loaded plugin has two halves. [`Plugin`] stays on the thread that loaded
//! it and handles parameters and saved state. [`Stage`] moves to the audio
//! thread and turns Leviathan's one-sample-at-a-time render into the blocks
//! plugins expect. Drop the `Stage` before its `Plugin`; see
//! [`Plugin::stage_alive`].
//!
//! Only CLAP is implemented. The public types carry nothing CLAP-specific, so
//! other formats can be added behind them.

mod clap;
mod scan;
mod stage;
#[cfg(feature = "test-plugin")]
mod test_gain;
#[cfg(all(test, feature = "test-plugin"))]
mod clap_tests;

pub use clap::{Param, Plugin};
pub use scan::{child_scan, find, installed, scan, Scan};
pub use stage::{Stage, Transport, BLOCK};
#[cfg(feature = "test-plugin")]
pub use test_gain::load_test_gain;

/// What a plugin says about itself, plus the file it came from.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Info {
    /// The plugin's own permanent identifier.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    pub path: std::path::PathBuf,
    /// False for instruments and note processors, which need notes to do anything.
    #[serde(default)]
    pub effect: bool,
}
