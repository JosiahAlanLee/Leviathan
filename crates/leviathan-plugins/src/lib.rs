// SPDX-License-Identifier: BSD-3-Clause
//! Hosting for third-party audio plugins.
//!
//! A loaded plugin has two halves. [`Plugin`] stays on the thread that loaded
//! it and handles parameters and saved state. [`Stage`] moves to the audio
//! thread and turns Leviathan's one-sample-at-a-time render into the blocks
//! plugins expect. Drop the `Stage` before its `Plugin`; see
//! [`Plugin::stage_alive`].
//!
//! CLAP, VST3 and (on macOS) Audio Units sit behind the same public types: effects and instruments,
//! parameters, saved state, sample-offset automation and notes, and CV
//! modulation. Native editors open in their own windows.

#[cfg(target_os = "macos")]
mod au;
mod automation;
mod clap;
mod curve_update;
mod format;
mod loading;
mod notes;
mod scan;
mod stage;
mod vst3;
mod window;
#[cfg(feature = "test-plugin")]
mod test_gain;
#[cfg(feature = "test-plugin")]
mod test_synth;
#[cfg(all(test, feature = "test-plugin"))]
mod clap_tests;

pub use clap::Param;
pub use format::{Plugin, Stage};
pub use loading::{Load, Loading};
pub use notes::{Voice, VOICES};
pub use scan::{child_scan, find, installed, scan, Scan};
pub use stage::{Transport, BLOCK};
#[cfg(feature = "test-plugin")]
pub use test_gain::load_test_gain;
#[cfg(feature = "test-plugin")]
pub use test_synth::load_test_synth;

pub const CLAP: &str = "clap";
pub const VST3: &str = "vst3";
pub const AU: &str = "au";
/// Audio Units have no file of their own, so they go by a made-up name such as
/// "aumu dls  appl.audiounit", never in a folder.
pub(crate) const AU_EXTENSION: &str = "audiounit";

/// The format identified by a plugin bundle's extension.
pub fn format_for_path(path: &std::path::Path) -> Option<&'static str> {
    let extension = path.extension()?;
    if extension.eq_ignore_ascii_case(CLAP) {
        Some(CLAP)
    } else if extension.eq_ignore_ascii_case("vst3") {
        Some(VST3)
    } else if extension == AU_EXTENSION && path.parent() == Some(std::path::Path::new("")) {
        Some(AU)
    } else {
        None
    }
}

/// Describe one file without loading its audio processor. Runs plugin code;
/// interactive callers should use the isolated [`scan`] instead.
pub fn describe(path: &std::path::Path) -> Result<Vec<Info>, String> {
    match format_for_path(path) {
        Some(CLAP) => clap::describe(path),
        Some(VST3) => vst3::describe(path),
        #[cfg(target_os = "macos")]
        Some(AU) => au::describe(path),
        _ => Err("unsupported plugin file extension".into()),
    }
}

fn default_format() -> String { CLAP.into() }

/// What a plugin says about itself, plus the file it came from (or the name
/// that stands in for one).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Info {
    /// The plugin's own permanent identifier.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default = "default_format")]
    pub format: String,
    pub path: std::path::PathBuf,
    /// False for instruments and note processors, which need notes to do anything.
    #[serde(default)]
    pub effect: bool,
    /// Makes sound from notes.
    #[serde(default)]
    pub instrument: bool,
}
