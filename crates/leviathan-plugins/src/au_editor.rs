// SPDX-License-Identifier: BSD-3-Clause
//! An Audio Unit's own Cocoa view in a host window, or the system's generic
//! view for a unit without one. Interface thread only.
use super::{discard, pair, Pending, Unit, GLOBAL};
use crate::window::HostWindow;
use block2::{DynBlock, RcBlock};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, NSObject, Sel};
use objc2::{ffi, msg_send, sel, MainThreadMarker};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView, NSViewController};
use objc2_audio_toolbox::{kAudioUnitProperty_CocoaUI, kAudioUnitProperty_RequestViewController, AudioUnit, AudioUnitGetProperty};
use objc2_core_foundation::{CFRetained, CFString, CFURL};
use objc2_foundation::{NSBundle, NSPoint, NSSize, NSString};
use std::ffi::c_void;
use std::mem::{size_of, transmute, ManuallyDrop};
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::time::Duration;

const DEFAULT: (u32, u32) = (640, 480);
/// After this long the user gets the plain view instead.
const VIEW_LIMIT: Duration = Duration::from_secs(10);

/// What a version 3 unit has in place of a Cocoa view.
pub(super) struct Controller(Retained<NSViewController>);
// SAFETY: only carried from the system's thread to the main one, and used there.
unsafe impl Send for Controller {}

/// Ask a version 3 unit for its view. None if it does not take the question.
pub(super) fn request(unit: Unit) -> Option<Pending<Controller>> {
    let (completion, pending) = pair(VIEW_LIMIT);
    let completion = Arc::new(completion);
    let block: RcBlock<dyn Fn(*mut NSViewController)> = RcBlock::new(move |controller: *mut NSViewController| {
        // SAFETY: null or a valid object, which gets a reference of our own.
        let controller = unsafe { Retained::retain(controller) }.map(Controller);
        discard(completion.finish(controller.ok_or_else(|| "it has no view".into())));
    });
    let block: *const DynBlock<dyn Fn(*mut NSViewController)> = RcBlock::as_ptr(&block);
    // SAFETY: the property is a block, which the unit copies.
    unsafe { unit.set(kAudioUnitProperty_RequestViewController, GLOBAL, 0, &block) }.ok()?;
    Some(pending)
}

pub(super) struct Editor {
    // Dropped by hand, inside a pool, so that nothing of the view outlives the unit.
    view: ManuallyDrop<Retained<NSView>>,
    /// Made the view. Some expect it to stay around as long.
    factory: ManuallyDrop<Option<Retained<NSObject>>>,
    window: HostWindow,
    resizable: bool,
}

impl Editor {
    pub fn open(unit: Unit, title: &str, controller: Option<Controller>) -> Result<Self, String> {
        MainThreadMarker::new().ok_or("windows can only open on the main thread")?;
        autoreleasepool(|_| {
            let (view, factory) = controller.map(|Controller(controller)| (controlled_view(&controller), Some(controller.into_super().into_super())))
                .or_else(|| own_view(unit).map(|(view, factory)| (view, Some(factory))))
                .or_else(|| Some((generic_view(unit)?, None)))
                .ok_or("this Audio Unit has no window")?;
            let resizable = view.autoresizingMask()
                .intersects(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
            // The view may also resize itself, and the window follows it. Left on,
            // autoresizing would answer that by growing the view a second time.
            view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewNotSizable);
            let window = HostWindow::open(title, extent(&view).unwrap_or(DEFAULT), resizable)?;
            view.setFrameOrigin(NSPoint::new(0.0, 0.0));
            // SAFETY: the window's content view, which the window keeps alive.
            unsafe { &*window.parent().cast::<NSView>() }.addSubview(&view);
            Ok(Self { view: ManuallyDrop::new(view), factory: ManuallyDrop::new(factory), window, resizable })
        })
    }

    /// Keep the view and its window the same size. False once the user closes it.
    pub fn run(&self) -> bool {
        let happened = self.window.poll();
        if happened.closed { return false; }
        if let Some((width, height)) = happened.resized.filter(|_| self.resizable) {
            self.view.setFrameSize(NSSize::new(width.into(), height.into()));
        }
        // The view has the last word, whether it moved by itself or refused a size.
        if let Some(size) = extent(&self.view) { self.window.resize(size); }
        true
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        autoreleasepool(|_| {
            self.window.hide(|| {});
            self.view.removeFromSuperview();
            // SAFETY: neither is used again.
            unsafe {
                ManuallyDrop::drop(&mut self.view);
                ManuallyDrop::drop(&mut self.factory);
            }
        });
    }
}

fn extent(view: &NSView) -> Option<(u32, u32)> {
    let size = view.frame().size;
    let size = (size.width.round() as u32, size.height.round() as u32);
    (size.0 > 0 && size.1 > 0).then_some(size)
}

fn controlled_view(controller: &NSViewController) -> Retained<NSView> {
    let view = controller.view();
    // Its frame may mean nothing before it is on screen, so go by the wish.
    let wish = controller.preferredContentSize();
    if wish.width > 0.0 && wish.height > 0.0 { view.setFrameSize(wish); }
    else if extent(&view).is_none() { view.setFrameSize(NSSize::new(DEFAULT.0.into(), DEFAULT.1.into())); }
    view
}

/// The view from the unit's own bundle.
fn own_view(unit: Unit) -> Option<(Retained<NSView>, Retained<NSObject>)> {
    // The property is a bundle URL followed by one or more class names.
    let words = unit.size(kAudioUnitProperty_CocoaUI, GLOBAL, 0) / size_of::<*const c_void>();
    if words < 2 { return None; }
    let mut raw: Vec<*mut c_void> = vec![ptr::null_mut(); words];
    let mut size = size_of_val(raw.as_slice()) as u32;
    // SAFETY: the buffer and its size match. Every reference returned is ours.
    let (url, names) = unsafe {
        if AudioUnitGetProperty(unit.0, kAudioUnitProperty_CocoaUI, GLOBAL, 0,
            NonNull::from(&mut raw[0]).cast(), NonNull::from(&mut size)) != 0 { return None; }
        let url = NonNull::new(raw[0]).map(|url| CFRetained::<CFURL>::from_raw(url.cast()));
        let names: Vec<_> = raw[1..].iter().filter_map(|&name| NonNull::new(name))
            .map(|name| CFRetained::<CFString>::from_raw(name.cast())).collect();
        (url?, names)
    };
    let path = url.to_file_path()?;
    let bundle = NSBundle::bundleWithPath(&NSString::from_str(path.to_str()?))?;
    let class = bundle.classNamed(&NSString::from_str(&names.first()?.to_string()))?;
    let make = sel!(uiViewForAudioUnit:withSize:);
    // SAFETY: a plain NSObject subclass that is asked for the AUCocoaUIBase
    // method by its documented signature, and returns an autoreleased view.
    unsafe {
        let factory: Option<Retained<NSObject>> = msg_send![class, new];
        let factory = factory?;
        let responds: bool = msg_send![&*factory, respondsToSelector: make];
        if !responds { return None; }
        // Units spell their handle's type in several ways over the years, which
        // `msg_send!` would reject in a debug build. All are the same pointer.
        let send: unsafe extern "C-unwind" fn(*const NSObject, Sel, AudioUnit, NSSize) -> *mut NSView =
            transmute(ffi::objc_msgSend as unsafe extern "C-unwind" fn());
        let preferred = NSSize::new(DEFAULT.0.into(), DEFAULT.1.into());
        let view = Retained::retain(send(&*factory, make, unit.0, preferred))?;
        Some((view, factory))
    }
}

/// A plain list of the parameters, from the system.
fn generic_view(unit: Unit) -> Option<Retained<NSView>> {
    // Loaded only when needed, like any other unit's view.
    let bundle = NSBundle::bundleWithPath(&NSString::from_str("/System/Library/Frameworks/CoreAudioKit.framework"))?;
    let class = bundle.classNamed(&NSString::from_str("AUGenericView"))?;
    // SAFETY: AUGenericView is an NSView. Init consumes what alloc returned and
    // gives back an object that is ours. The type spelling differs as above.
    unsafe {
        let send: unsafe extern "C-unwind" fn(*mut AnyObject, Sel, AudioUnit) -> *mut NSView =
            transmute(ffi::objc_msgSend as unsafe extern "C-unwind" fn());
        Retained::from_raw(send(ffi::objc_alloc(class), sel!(initWithAudioUnit:), unit.0))
    }
}
