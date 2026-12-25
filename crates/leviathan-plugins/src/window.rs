// SPDX-License-Identifier: BSD-3-Clause
//! A plain top-level window for a plug-in to draw its editor in. Used only on
//! the plug-in's owner thread, which must also be the interface thread.
#![cfg_attr(not(any(target_os = "linux", target_os = "macos", windows)), allow(dead_code))]
#[cfg_attr(target_os = "linux", path = "window/x11.rs")]
#[cfg_attr(target_os = "macos", path = "window/cocoa.rs")]
#[cfg_attr(windows, path = "window/win32.rs")]
#[cfg_attr(not(any(target_os = "linux", target_os = "macos", windows)), path = "window/none.rs")]
mod platform;
pub(crate) use platform::*;

const MAX_SIDE: u32 = 8192;

/// What the user did to the window since the last look.
#[derive(Default)]
pub(crate) struct Happened {
    pub closed: bool,
    pub resized: Option<(u32, u32)>,
}

fn usable(size: (u32, u32)) -> (u32, u32) { (size.0.clamp(1, MAX_SIDE), size.1.clamp(1, MAX_SIDE)) }
