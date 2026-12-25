// SPDX-License-Identifier: BSD-3-Clause
//! AppKit. The application's own event loop also runs these windows and the
//! plug-in's views, so nothing here pumps events. Sizes are in points.
use super::{usable, Happened};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSBackingStoreType, NSColor, NSView, NSWindow, NSWindowDelegate, NSWindowStyleMask};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use std::cell::Cell;
use std::ffi::c_void;

/// Whether plug-ins can open windows here at all.
pub(crate) const AVAILABLE: bool = true;

define_class!(
    // SAFETY: NSObject has no subclassing requirements and there is no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LeviathanPluginWindowDelegate"]
    #[ivars = Cell<bool>]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSWindowDelegate for Delegate {
        /// The editor must go before its window does, so the owner closes both.
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _window: &NSWindow) -> bool {
            self.ivars().set(true);
            false
        }
    }
);

pub(crate) struct HostWindow {
    window: Retained<NSWindow>,
    view: Retained<NSView>,
    delegate: Retained<Delegate>,
    size: Cell<(u32, u32)>,
}

fn points(size: (u32, u32)) -> NSSize { NSSize::new(size.0.into(), size.1.into()) }

impl HostWindow {
    pub fn open(title: &str, size: (u32, u32), resizable: bool) -> Result<Self, String> {
        let main = MainThreadMarker::new().ok_or("windows can only open on the main thread")?;
        let size = usable(size);
        let mut style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable;
        if resizable { style |= NSWindowStyleMask::Resizable; }
        let delegate = Delegate::alloc(main).set_ivars(Cell::new(false));
        // SAFETY: plain NSObject init.
        let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
        // SAFETY: on the main thread, with a finite content rectangle.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(main), NSRect::new(NSPoint::new(0.0, 0.0), points(size)), style,
                NSBackingStoreType::Buffered, false,
            )
        };
        // SAFETY: `Retained` owns the window, so closing must not release it as well.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(title));
        window.setBackgroundColor(Some(&NSColor::blackColor()));
        window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        let view = window.contentView().ok_or("the window has no content view")?;
        window.center();
        window.makeKeyAndOrderFront(None);
        Ok(Self { window, view, delegate, size: Cell::new(size) })
    }

    /// What a plug-in attaches its editor to: the content NSView.
    pub fn parent(&self) -> *mut c_void { Retained::as_ptr(&self.view).cast_mut().cast() }

    /// AppKit scales views itself.
    pub fn scale() -> Option<f64> { None }

    pub fn resize(&self, size: (u32, u32)) {
        let size = usable(size);
        if self.size.replace(size) == size { return; }
        // Cocoa measures from the bottom, so keep the title bar where it is.
        let mut content = self.window.contentRectForFrameRect(self.window.frame());
        content.origin.y += content.size.height - f64::from(size.1);
        content.size = points(size);
        self.window.setFrame_display(self.window.frameRectForContentRect(content), true);
    }

    /// Hide the window while its editor still runs, so that the editor hears it
    /// lost the keyboard. AppKit tells it before this returns.
    pub fn hide(&self, _run: impl FnMut()) {
        self.window.makeFirstResponder(None);
        self.window.orderOut(None);
    }

    pub fn poll(&self) -> Happened {
        let content = self.view.frame().size;
        let size = (content.width.round() as u32, content.height.round() as u32);
        // The host's own resizes arrive here too.
        Happened {
            closed: self.delegate.ivars().get(),
            resized: (size.0 > 0 && size.1 > 0 && self.size.replace(size) != size).then_some(size),
        }
    }
}

impl Drop for HostWindow {
    fn drop(&mut self) {
        self.window.setDelegate(None);
        self.window.close();
    }
}
