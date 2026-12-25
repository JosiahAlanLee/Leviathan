// SPDX-License-Identifier: BSD-3-Clause
//! The awkward class's editor. It draws nothing, and checks its host by acting:
//! attached -> timer on the host's event loop, or the system's own where there
//! is one -> resize request -> knob edit
//! from another thread.
use super::GAIN_ID;
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use vst3::Steinberg::Linux::{IRunLoop, IRunLoopTrait, ITimerHandler, ITimerHandlerTrait};
use vst3::Steinberg::Vst::{IComponentHandler, IComponentHandlerTrait};
use vst3::Steinberg::{
    kInvalidArgument, kPlatformTypeHWND, kPlatformTypeNSView, kPlatformTypeX11EmbedWindowID, kResultFalse, kResultOk, tresult, IPlugFrame,
    IPlugFrameTrait, IPlugView, IPlugViewTrait, ViewRect,
};
use vst3::{Class, ComPtr, ComRef, ComWrapper};

pub const EDITED: f64 = 0.25;

pub struct State {
    handler: Option<ComPtr<IComponentHandler>>,
    shown: Arc<AtomicU64>,
    frame: Mutex<Option<ComPtr<IPlugFrame>>>,
    timer: Mutex<Option<ComPtr<ITimerHandler>>>,
    #[cfg(any(windows, target_os = "macos"))]
    native: Mutex<Option<crate::native::Child>>,
    view: AtomicPtr<IPlugView>,
    attached: AtomicBool,
}

struct View(Arc<State>);
struct Timer(Arc<State>);
impl Class for View { type Interfaces = (IPlugView,); }
impl Class for Timer { type Interfaces = (ITimerHandler,); }

pub fn create(handler: Option<ComPtr<IComponentHandler>>, shown: Arc<AtomicU64>) -> *mut IPlugView {
    let state = Arc::new(State {
        handler, shown, frame: Mutex::default(), timer: Mutex::default(),
        #[cfg(any(windows, target_os = "macos"))]
        native: Mutex::default(),
        view: AtomicPtr::default(), attached: AtomicBool::new(false),
    });
    let view = ComWrapper::new(View(Arc::clone(&state))).to_com_ptr::<IPlugView>().expect("view interface");
    state.view.store(view.as_ptr(), Ordering::Release);
    view.into_raw()
}

impl State {
    fn run_loop(&self) -> Option<ComPtr<IRunLoop>> {
        self.frame.lock().unwrap().as_ref()?.cast::<IRunLoop>()
    }
    fn stop_timer(&self) {
        let timer = self.timer.lock().unwrap().take();
        if let (Some(timer), Some(run_loop)) = (timer, self.run_loop()) {
            unsafe { run_loop.unregisterTimer(timer.as_ptr()) };
        }
    }
}

impl State {
    pub fn tick(&self) {
        // Unregistering from inside the callback is common, and must be safe.
        self.stop_timer();
        let frame = self.frame.lock().unwrap().clone();
        if let Some(frame) = frame {
            let mut size = ViewRect { left: 0, top: 0, right: 320, bottom: 240 };
            unsafe { frame.resizeView(self.view.load(Ordering::Acquire), &mut size) };
        }
    }
}

impl ITimerHandlerTrait for Timer {
    unsafe fn onTimer(&self) { self.0.tick(); }
}

impl IPlugViewTrait for View {
    unsafe fn isPlatformTypeSupported(&self, kind: *const c_char) -> tresult {
        let ours = if cfg!(windows) { kPlatformTypeHWND } else if cfg!(target_os = "macos") { kPlatformTypeNSView } else { kPlatformTypeX11EmbedWindowID };
        if !kind.is_null() && unsafe { CStr::from_ptr(kind) == CStr::from_ptr(ours) } { kResultOk } else { kResultFalse }
    }
    unsafe fn attached(&self, parent: *mut c_void, _kind: *const c_char) -> tresult {
        if parent.is_null() || self.0.attached.swap(true, Ordering::AcqRel) {
            return kResultFalse;
        }
        #[cfg(any(windows, target_os = "macos"))]
        if self.0.run_loop().is_none() {
            let child = unsafe { crate::native::Child::open(parent, Arc::clone(&self.0)) };
            let opened = child.is_some();
            *self.0.native.lock().unwrap() = child;
            return if opened { kResultOk } else { kResultFalse };
        }
        let Some(run_loop) = self.0.run_loop() else { return kResultFalse };
        let timer = ComWrapper::new(Timer(Arc::clone(&self.0))).to_com_ptr::<ITimerHandler>().expect("timer");
        let result = unsafe { run_loop.registerTimer(timer.as_ptr(), 1) };
        *self.0.timer.lock().unwrap() = Some(timer);
        result
    }
    unsafe fn removed(&self) -> tresult {
        self.0.stop_timer();
        #[cfg(any(windows, target_os = "macos"))]
        drop(self.0.native.lock().unwrap().take());
        if self.0.attached.swap(false, Ordering::AcqRel) { kResultOk } else { kResultFalse }
    }
    unsafe fn onWheel(&self, _distance: f32) -> tresult { kResultFalse }
    unsafe fn onKeyDown(&self, _key: u16, _code: i16, _modifiers: i16) -> tresult { kResultFalse }
    unsafe fn onKeyUp(&self, _key: u16, _code: i16, _modifiers: i16) -> tresult { kResultFalse }
    unsafe fn getSize(&self, size: *mut ViewRect) -> tresult {
        let Some(size) = (unsafe { size.as_mut() }) else { return kInvalidArgument };
        *size = ViewRect { left: 0, top: 0, right: 200, bottom: 100 };
        kResultOk
    }
    unsafe fn onSize(&self, size: *mut ViewRect) -> tresult {
        let Some(size) = (unsafe { size.as_ref() }) else { return kInvalidArgument };
        if (size.right, size.bottom) == (320, 240) {
            self.0.shown.store(EDITED.to_bits(), Ordering::Release);
            // Against the rules, but editors with a drawing thread really do this.
            let state = Arc::clone(&self.0);
            let _ = std::thread::spawn(move || {
                if let Some(handler) = &state.handler {
                    unsafe {
                        handler.beginEdit(GAIN_ID);
                        handler.performEdit(GAIN_ID, 0.625);
                        handler.performEdit(GAIN_ID, 0.5);
                        handler.performEdit(GAIN_ID, EDITED);
                        handler.endEdit(GAIN_ID);
                    }
                }
            }).join();
        }
        kResultOk
    }
    unsafe fn onFocus(&self, _state: u8) -> tresult { kResultOk }
    unsafe fn setFrame(&self, frame: *mut IPlugFrame) -> tresult {
        *self.0.frame.lock().unwrap() = unsafe { ComRef::from_raw(frame) }.map(|frame| frame.to_com_ptr());
        kResultOk
    }
    unsafe fn canResize(&self) -> tresult { kResultFalse }
    unsafe fn checkSizeConstraint(&self, _size: *mut ViewRect) -> tresult { kResultOk }
}
