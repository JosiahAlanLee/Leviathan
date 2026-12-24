// SPDX-License-Identifier: BSD-3-Clause
//! A VST3 editor in its own X11 window. Everything here runs on the owner
//! thread, driven by `Plugin::idle`.
use super::*;
use crate::window::{ready, HostWindow, EVENT_BUDGET};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vst3::Steinberg::Linux::{
    IEventHandler, IEventHandlerTrait, IRunLoop, IRunLoopTrait, ITimerHandler, ITimerHandlerTrait,
};
use vst3::Steinberg::Vst::ViewType::kEditor;
use vst3::Steinberg::{
    kPlatformTypeX11EmbedWindowID, IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewTrait, ViewRect,
};

struct Timer {
    handler: ComPtr<ITimerHandler>,
    period: Duration,
    due: Instant,
}

/// The host side of the view: resize requests, and the event loop that plug-ins
/// ask this same object for on Linux.
struct Frame {
    window: Rc<HostWindow>,
    timers: RefCell<Vec<Timer>>,
    events: RefCell<Vec<(ComPtr<IEventHandler>, i32)>>,
}
impl Class for Frame { type Interfaces = (IPlugFrame, IRunLoop); }

impl IPlugFrameTrait for Frame {
    unsafe fn resizeView(&self, view: *mut IPlugView, size: *mut ViewRect) -> tresult {
        let (Some(view), Some(size)) = (unsafe { ComRef::from_raw(view) }, unsafe { size.as_ref() }) else {
            return kInvalidArgument;
        };
        let mut size = *size;
        let Some(pixels) = extent(&size) else { return kInvalidArgument };
        self.window.resize(pixels);
        unsafe { view.onSize(&mut size) }
    }
}

// CHOW Tape (JUCE 6.1.6) batches pointer motion for seconds when it
// adopts the host run loop. Offer resize only so it keeps its own pump.
struct ResizeOnly(ComWrapper<Frame>);
impl Class for ResizeOnly { type Interfaces = (IPlugFrame,); }
impl IPlugFrameTrait for ResizeOnly {
    unsafe fn resizeView(&self, view: *mut IPlugView, size: *mut ViewRect) -> tresult {
        unsafe { self.0.resizeView(view, size) }
    }
}

impl IRunLoopTrait for Frame {
    unsafe fn registerEventHandler(&self, handler: *mut IEventHandler, fd: i32) -> tresult {
        let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else { return kInvalidArgument };
        self.events.borrow_mut().push((handler.to_com_ptr(), fd));
        kResultOk
    }
    unsafe fn unregisterEventHandler(&self, handler: *mut IEventHandler) -> tresult {
        let gone = take(&self.events, |(known, _)| known.as_ptr() == handler);
        if gone.is_empty() { kInvalidArgument } else { kResultOk }
    }
    unsafe fn registerTimer(&self, handler: *mut ITimerHandler, milliseconds: u64) -> tresult {
        let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else { return kInvalidArgument };
        let period = Duration::from_millis(milliseconds.clamp(1, 60_000));
        self.timers.borrow_mut().push(Timer { handler: handler.to_com_ptr(), period, due: Instant::now() + period });
        kResultOk
    }
    unsafe fn unregisterTimer(&self, handler: *mut ITimerHandler) -> tresult {
        let gone = take(&self.timers, |timer| timer.handler.as_ptr() == handler);
        if gone.is_empty() { kInvalidArgument } else { kResultOk }
    }
}

/// Remove matches and hand them back, so that a plug-in's destructor never runs
/// while the list is borrowed.
fn take<T>(list: &RefCell<Vec<T>>, matches: impl Fn(&T) -> bool) -> Vec<T> {
    let mut list = list.borrow_mut();
    let (gone, kept) = list.drain(..).partition(|item| matches(item));
    *list = kept;
    gone
}

impl Frame {
    /// Handlers may register and unregister from inside their own callbacks, so
    /// nothing stays borrowed during a call and each one is checked just before.
    fn run(&self) {
        // Some toolkits take one event per call, so keep going until all are
        // quiet. Otherwise a drag would lag behind whenever the host draws slowly.
        let give_up = Instant::now() + EVENT_BUDGET;
        loop {
            let mut quiet = true;
            let events: Vec<_> = self.events.borrow().clone();
            for (handler, fd) in events {
                let registered = self.events.borrow().iter()
                    .any(|(known, known_fd)| known.as_ptr() == handler.as_ptr() && *known_fd == fd);
                if registered && ready(fd, libc::POLLIN) != 0 {
                    unsafe { handler.onFDIsSet(fd) };
                    quiet = false;
                }
            }
            if quiet || Instant::now() >= give_up { break; }
        }
        let now = Instant::now();
        let mut due = Vec::new();
        for timer in self.timers.borrow_mut().iter_mut().filter(|timer| timer.due <= now) {
            // A late timer fires once, not once for every period missed.
            timer.due = now + timer.period;
            due.push(timer.handler.clone());
        }
        for handler in due {
            let registered = self.timers.borrow().iter().any(|timer| timer.handler.as_ptr() == handler.as_ptr());
            if registered { unsafe { handler.onTimer() }; }
        }
    }
}

fn extent(rect: &ViewRect) -> Option<(u32, u32)> {
    let side = |low: i32, high: i32| u32::try_from(high.checked_sub(low)?).ok().filter(|&side| side > 0);
    Some((side(rect.left, rect.right)?, side(rect.top, rect.bottom)?))
}

pub(super) struct Editor {
    view: ComPtr<IPlugView>,
    frame: ComWrapper<Frame>,
    resize_only: Option<ComWrapper<ResizeOnly>>,
    window: Rc<HostWindow>,
    attached: bool,
}

impl Editor {
    pub fn open(controller: &ComPtr<IEditController>, title: &str, plugin_loop: bool) -> Result<Self, String> {
        // SAFETY: createView returns a reference that this value now owns.
        let view = unsafe { ComPtr::from_raw(controller.createView(kEditor)) }
            .ok_or("this plug-in has no window of its own")?;
        if unsafe { view.isPlatformTypeSupported(kPlatformTypeX11EmbedWindowID) } != kResultOk {
            return Err("this plug-in's window does not support X11".into());
        }
        let resizable = unsafe { view.canResize() } == kResultOk;
        let size = measure(&view).unwrap_or((640, 480));
        let window = Rc::new(HostWindow::open(title, size, resizable)?);
        let frame = ComWrapper::new(Frame {
            window: Rc::clone(&window), timers: RefCell::default(), events: RefCell::default(),
        });
        let resize_only = plugin_loop.then(|| ComWrapper::new(ResizeOnly(frame.clone())));
        let mut editor = Self { view, frame, resize_only, window, attached: false };
        let frame = match &editor.resize_only {
            Some(proxy) => proxy.as_com_ref::<IPlugFrame>(),
            None => editor.frame.as_com_ref::<IPlugFrame>(),
        }.expect("frame interface").as_ptr();
        // Plug-ins look for the event loop here, so it must come before attached().
        unsafe { editor.view.setFrame(frame) };
        let parent = editor.window.id() as usize as *mut c_void;
        if unsafe { editor.view.attached(parent, kPlatformTypeX11EmbedWindowID) } != kResultOk {
            return Err("the plug-in could not open its window".into());
        }
        editor.attached = true;
        // Some views only know their size once they exist.
        if let Some(size) = measure(&editor.view) { editor.window.resize(size); }
        Ok(editor)
    }

    /// Run the plug-in's timers and events. False once the user closes it.
    pub fn run(&self) -> bool {
        let happened = self.window.poll();
        if happened.closed { return false; }
        if let Some((width, height)) = happened.resized {
            let mut rect = ViewRect { left: 0, top: 0, right: width as i32, bottom: height as i32 };
            unsafe {
                self.view.checkSizeConstraint(&mut rect);
                self.view.onSize(&mut rect);
            }
        }
        self.frame.run();
        true
    }
}

fn measure(view: &ComPtr<IPlugView>) -> Option<(u32, u32)> {
    let mut rect = ViewRect { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { view.getSize(&mut rect) } != kResultOk { return None; }
    extent(&rect)
}

impl Drop for Editor {
    fn drop(&mut self) {
        if self.attached { self.window.hide(|| self.frame.run()); }
        // The view must let go before its parent window is destroyed, or its
        // toolkit can hit a fatal X error.
        unsafe {
            if self.attached { self.view.removed(); }
            self.view.setFrame(ptr::null_mut());
        }
    }
}
