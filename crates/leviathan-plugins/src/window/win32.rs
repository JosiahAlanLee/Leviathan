// SPDX-License-Identifier: BSD-3-Clause
//! Win32. The interface thread's own message loop also runs these windows and
//! the plug-in's child windows, so nothing here pumps messages.
use super::{usable, Happened};
use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::rc::Rc;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Whether plug-ins can open windows here at all.
pub(crate) const AVAILABLE: bool = true;

/// Written by the window procedure, which Windows may call at any time on this
/// thread, including from inside the calls below.
#[derive(Default)]
struct State {
    closed: Cell<bool>,
    size: Cell<(u32, u32)>,
}

pub(crate) struct HostWindow {
    window: HWND,
    style: WINDOW_STYLE,
    state: Rc<State>,
    size: Cell<(u32, u32)>,
}

fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain([0]).collect() }

unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: set by `open` to a state that outlives the window, and cleared before it goes.
    let state = unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const State).as_ref() };
    match (message, state) {
        // The editor must go before its window does, so the owner closes both.
        (WM_CLOSE, Some(state)) => { state.closed.set(true); 0 }
        (WM_SIZE, Some(state)) if wparam != SIZE_MINIMIZED as usize => {
            state.size.set((lparam as u32 & 0xffff, lparam as u32 >> 16));
            0
        }
        (WM_SETFOCUS, _) => {
            let child = unsafe { GetWindow(window, GW_CHILD) };
            if !child.is_null() { unsafe { SetFocus(child) }; }
            0
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// The outer size of a window whose inside is `size`.
fn outer(size: (u32, u32), style: WINDOW_STYLE, dpi: u32) -> (i32, i32) {
    let mut rect = RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 };
    unsafe { AdjustWindowRectExForDpi(&mut rect, style, 0, 0, dpi) };
    (rect.right - rect.left, rect.bottom - rect.top)
}

impl HostWindow {
    pub fn open(title: &str, size: (u32, u32), resizable: bool) -> Result<Self, String> {
        let size = usable(size);
        let mut style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        if resizable { style |= WS_THICKFRAME | WS_MAXIMIZEBOX; }
        let (class, title) = (wide("LeviathanPluginWindow"), wide(title));
        // SAFETY: the strings outlive the calls that read them, and every handle
        // is this process's own.
        let window = unsafe {
            let instance = GetModuleHandleW(null_mut());
            // Registering it again fails, which is fine.
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(procedure),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: GetStockObject(BLACK_BRUSH),
                lpszMenuName: null_mut(),
                lpszClassName: class.as_ptr(),
                hIconSm: null_mut(),
            });
            let (width, height) = outer(size, style, GetDpiForSystem());
            CreateWindowExW(0, class.as_ptr(), title.as_ptr(), style, CW_USEDEFAULT, CW_USEDEFAULT,
                width, height, null_mut(), null_mut(), instance, null_mut())
        };
        if window.is_null() {
            return Err(format!("could not open a window: {}", std::io::Error::last_os_error()));
        }
        let state = Rc::new(State { size: Cell::new(size), ..Default::default() });
        unsafe {
            SetWindowLongPtrW(window, GWLP_USERDATA, Rc::as_ptr(&state) as isize);
            ShowWindow(window, SW_SHOWNORMAL);
        }
        let window = Self { window, style, state, size: Cell::new((0, 0)) };
        // The window may have opened on a monitor with another scale.
        window.resize(size);
        Ok(window)
    }

    /// What a plug-in attaches its editor to: the HWND.
    pub fn parent(&self) -> *mut c_void { self.window }

    /// How much larger than 96 dpi new windows are drawn. Sizes are in pixels.
    pub fn scale() -> Option<f64> { Some(f64::from(unsafe { GetDpiForSystem() }.max(1)) / 96.0) }

    pub fn resize(&self, size: (u32, u32)) {
        let size = usable(size);
        if self.size.replace(size) == size { return; }
        unsafe {
            let (width, height) = outer(size, self.style, GetDpiForWindow(self.window));
            SetWindowPos(self.window, null_mut(), 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    /// Hide the window while its editor still runs, so that the editor hears it
    /// lost the keyboard. Windows tells it before this returns.
    pub fn hide(&self, _run: impl FnMut()) { unsafe { ShowWindow(self.window, SW_HIDE) }; }

    pub fn poll(&self) -> Happened {
        let size = self.state.size.get();
        // The host's own resizes arrive here too.
        Happened {
            closed: self.state.closed.get() || unsafe { IsWindow(self.window) } == 0,
            resized: (size.0 > 0 && size.1 > 0 && self.size.replace(size) != size).then_some(size),
        }
    }
}

impl Drop for HostWindow {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.window, GWLP_USERDATA, 0);
            DestroyWindow(self.window);
        }
    }
}
