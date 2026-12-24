// SPDX-License-Identifier: BSD-3-Clause
//! Android has no plug-in windows.
use super::Happened;
use std::ffi::c_void;

pub(crate) const AVAILABLE: bool = false;

pub(crate) struct HostWindow;

impl HostWindow {
    pub fn open(_: &str, _: (u32, u32), _: bool) -> Result<Self, String> {
        Err("plug-in windows are not available on this system".into())
    }
    pub fn parent(&self) -> *mut c_void { std::ptr::null_mut() }
    pub fn scale() -> Option<f64> { None }
    pub fn resize(&self, _: (u32, u32)) {}
    pub fn hide(&self, _: impl FnMut()) {}
    pub fn poll(&self) -> Happened { Happened::default() }
}
