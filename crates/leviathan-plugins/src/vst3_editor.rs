// SPDX-License-Identifier: BSD-3-Clause
//! A VST3 editor in its own window. Everything here runs on the owner
//! thread, driven by `Plugin::idle`.
use super::*;
use crate::window::HostWindow;
use std::rc::Rc;
#[cfg(target_os = "linux")]
use run_loop::*;
use vst3::Steinberg::Vst::ViewType::kEditor;
use vst3::Steinberg::{
    kPlatformTypeHWND, kPlatformTypeNSView, kPlatformTypeX11EmbedWindowID, FIDString, IPlugFrame,
    IPlugFrameTrait, IPlugView, IPlugViewContentScaleSupport, IPlugViewContentScaleSupportTrait,
    IPlugViewTrait, ViewRect,
};

#[cfg(target_os = "linux")]
#[path = "vst3_run_loop.rs"]
mod run_loop;

/// What `HostWindow::parent` is, in VST3's terms.
fn platform() -> FIDString {
    if cfg!(windows) { kPlatformTypeHWND } else if cfg!(target_os = "macos") { kPlatformTypeNSView } else { kPlatformTypeX11EmbedWindowID }
}

/// The host side of the view: resize requests, and the event loop that plug-ins
/// ask this same object for on Linux. Other systems have one of their own.
struct Frame {
    window: Rc<HostWindow>,
    #[cfg(target_os = "linux")]
    run_loop: RunLoop,
}
#[cfg(target_os = "linux")]
impl Class for Frame { type Interfaces = (IPlugFrame, IRunLoop); }
#[cfg(not(target_os = "linux"))]
impl Class for Frame { type Interfaces = (IPlugFrame,); }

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

impl Frame {
    fn run(&self) {
        #[cfg(target_os = "linux")]
        self.run_loop.run();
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
        if unsafe { view.isPlatformTypeSupported(platform()) } != kResultOk {
            return Err("this plug-in's window does not work on this system".into());
        }
        let resizable = unsafe { view.canResize() } == kResultOk;
        let size = measure(&view).unwrap_or((640, 480));
        let window = Rc::new(HostWindow::open(title, size, resizable)?);
        let frame = ComWrapper::new(Frame {
            window: Rc::clone(&window),
            #[cfg(target_os = "linux")]
            run_loop: RunLoop::default(),
        });
        let resize_only = plugin_loop.then(|| ComWrapper::new(ResizeOnly(frame.clone())));
        let mut editor = Self { view, frame, resize_only, window, attached: false };
        let frame = match &editor.resize_only {
            Some(proxy) => proxy.as_com_ref::<IPlugFrame>(),
            None => editor.frame.as_com_ref::<IPlugFrame>(),
        }.expect("frame interface").as_ptr();
        // Plug-ins look for the event loop here, so it must come before attached().
        unsafe { editor.view.setFrame(frame) };
        if let (Some(scale), Some(view)) = (HostWindow::scale(), editor.view.cast::<IPlugViewContentScaleSupport>()) {
            unsafe { view.setContentScaleFactor(scale as f32) };
        }
        if unsafe { editor.view.attached(editor.window.parent(), platform()) } != kResultOk {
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
