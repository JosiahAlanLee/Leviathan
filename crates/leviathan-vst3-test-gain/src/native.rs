// SPDX-License-Identifier: BSD-3-Clause
//! A child of the host's window with a timer on the thread's own event loop,
//! as real editors have on Windows and macOS.
use crate::view::State;
use std::ffi::c_void;
use std::sync::Arc;

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub struct Child {
        window: usize,
        _state: Arc<State>,
    }

    unsafe extern "system" fn tick(window: HWND, _: u32, id: usize, _: u32) {
        // SAFETY: `Child` keeps the state alive for as long as the window has a timer.
        unsafe {
            KillTimer(window, id);
            if let Some(state) = (GetWindowLongPtrW(window, GWLP_USERDATA) as *const State).as_ref() { state.tick(); }
        }
    }

    impl Child {
        /// # Safety
        /// `parent` must be an HWND.
        pub unsafe fn open(parent: *mut c_void, state: Arc<State>) -> Option<Self> {
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            unsafe {
                let window = CreateWindowExW(0, class.as_ptr(), null_mut(), WS_CHILD | WS_VISIBLE,
                    0, 0, 200, 100, parent, null_mut(), null_mut(), null_mut());
                if window.is_null() { return None; }
                SetWindowLongPtrW(window, GWLP_USERDATA, Arc::as_ptr(&state) as isize);
                SetTimer(window, 1, 1, Some(tick));
                Some(Self { window: window as usize, _state: state })
            }
        }
    }

    impl Drop for Child {
        // SAFETY: the window belongs to this value. Destroying it also ends its timer.
        fn drop(&mut self) { unsafe { DestroyWindow(self.window as HWND) }; }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObjectProtocol};
    use objc2::{ClassType, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::NSView;
    use objc2_core_foundation::{
        kCFRunLoopCommonModes, CFAbsoluteTimeGetCurrent, CFRetained, CFRunLoop, CFRunLoopTimer, CFRunLoopTimerContext,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    pub struct Child {
        view: Retained<NSView>,
        timer: CFRetained<CFRunLoopTimer>,
        _state: Arc<State>,
    }
    // SAFETY: only ever touched by the main thread, which `open` checks.
    unsafe impl Send for Child {}

    unsafe extern "C-unwind" fn tick(_: *mut CFRunLoopTimer, info: *mut c_void) {
        // SAFETY: `Child` keeps the state alive until it has stopped the timer.
        if let Some(state) = unsafe { (info as *const State).as_ref() } { state.tick(); }
    }

    impl Child {
        /// # Safety
        /// `parent` must be an Objective-C object.
        pub unsafe fn open(parent: *mut c_void, state: Arc<State>) -> Option<Self> {
            let main = MainThreadMarker::new()?;
            let parent = unsafe { parent.cast::<AnyObject>().as_ref() }?.downcast_ref::<NSView>()?;
            debug_assert!(parent.isKindOfClass(NSView::class()));
            let view = NSView::initWithFrame(NSView::alloc(main), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(200.0, 100.0)));
            parent.addSubview(&view);
            let mut context = CFRunLoopTimerContext {
                version: 0, info: Arc::as_ptr(&state).cast_mut().cast(), retain: None, release: None, copyDescription: None,
            };
            unsafe {
                // Once, a millisecond from now.
                let timer = CFRunLoopTimer::new(None, CFAbsoluteTimeGetCurrent() + 0.001, 0.0, 0, 0, Some(tick), &mut context)?;
                CFRunLoop::current()?.add_timer(Some(&timer), kCFRunLoopCommonModes);
                Some(Self { view, timer, _state: state })
            }
        }
    }

    impl Drop for Child {
        fn drop(&mut self) {
            self.timer.invalidate();
            self.view.removeFromSuperview();
        }
    }
}

pub use imp::Child;
