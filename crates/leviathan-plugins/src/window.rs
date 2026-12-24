// SPDX-License-Identifier: BSD-3-Clause
//! A plain top-level X11 window for a plug-in to draw its editor in. Used only
//! on the plug-in's owner thread. On Wayland it appears through XWayland.
use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const MAX_SIDE: u32 = 8192;
/// How long to wait for a plug-in's own drawing thread when closing.
const CLOSING: Duration = Duration::from_millis(300);

pub(crate) struct HostWindow {
    connection: RustConnection,
    id: u32,
    delete: u32,
    size: Cell<(u32, u32)>,
    resizable: bool,
}

/// What the user did to the window since the last look.
#[derive(Default)]
pub(crate) struct Happened {
    pub closed: bool,
    pub resized: Option<(u32, u32)>,
}

impl HostWindow {
    pub fn open(title: &str, size: (u32, u32), resizable: bool) -> Result<Self, String> {
        Self::try_open(title, size, resizable).map_err(|error| format!("could not open an X11 window: {error}"))
    }

    fn try_open(title: &str, size: (u32, u32), resizable: bool) -> Result<Self, Box<dyn std::error::Error>> {
        survive_x_errors();
        let size = usable(size);
        let (connection, screen) = x11rb::connect(None)?;
        let screen = &connection.setup().roots[screen];
        let id = connection.generate_id()?;
        connection.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT, id, screen.root, 0, 0, size.0 as u16, size.1 as u16, 0,
            WindowClass::INPUT_OUTPUT, x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new().background_pixel(screen.black_pixel).event_mask(EventMask::STRUCTURE_NOTIFY),
        )?.check()?;
        let atom = |name: &str| -> Result<u32, Box<dyn std::error::Error>> {
            Ok(connection.intern_atom(false, name.as_bytes())?.reply()?.atom)
        };
        let (protocols, delete) = (atom("WM_PROTOCOLS")?, atom("WM_DELETE_WINDOW")?);
        let (name, utf8) = (atom("_NET_WM_NAME")?, atom("UTF8_STRING")?);
        connection.change_property32(PropMode::REPLACE, id, protocols, AtomEnum::ATOM, &[delete])?;
        connection.change_property8(PropMode::REPLACE, id, name, utf8, title.as_bytes())?;
        connection.change_property8(PropMode::REPLACE, id, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes())?;
        connection.change_property8(PropMode::REPLACE, id, AtomEnum::WM_CLASS, AtomEnum::STRING, b"leviathan-plugin\0Leviathan\0")?;
        let window = Self { connection, id, delete, size: Cell::new(size), resizable };
        window.hint(size)?;
        window.connection.map_window(id)?;
        // The plug-in uses its own connection, so the window must exist first.
        window.connection.sync()?;
        Ok(window)
    }

    /// Tell the window manager not to offer a resize the plug-in can't follow.
    fn hint(&self, size: (u32, u32)) -> Result<(), Box<dyn std::error::Error>> {
        if !self.resizable {
            let fixed = Some((size.0 as i32, size.1 as i32));
            WmSizeHints { min_size: fixed, max_size: fixed, ..Default::default() }
                .set_normal_hints(&self.connection, self.id)?;
        }
        Ok(())
    }

    pub fn id(&self) -> u32 { self.id }

    pub fn resize(&self, size: (u32, u32)) {
        let size = usable(size);
        if self.size.replace(size) == size { return; }
        let _ = self.hint(size);
        let _ = self.connection.configure_window(self.id, &ConfigureWindowAux::new().width(size.0).height(size.1));
        let _ = self.connection.sync();
    }

    /// Hide the window while its editor still runs, so that the editor hears it
    /// lost the keyboard. Some crash if closed with a control still focused.
    pub fn hide(&self, mut run: impl FnMut()) {
        let _ = self.connection.unmap_window(self.id);
        let _ = self.connection.sync();
        for _ in 0..8 {
            run();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn has_children(&self) -> bool {
        self.connection.query_tree(self.id).ok().and_then(|tree| tree.reply().ok())
            .is_some_and(|tree| !tree.children.is_empty())
    }

    pub fn poll(&self) -> Happened {
        let mut happened = Happened::default();
        loop {
            match self.connection.poll_for_event() {
                Ok(Some(Event::ClientMessage(event))) if event.data.as_data32()[0] == self.delete => happened.closed = true,
                Ok(Some(Event::DestroyNotify(event))) if event.window == self.id => happened.closed = true,
                Ok(Some(Event::ConfigureNotify(event))) if event.window == self.id => {
                    happened.resized = Some((event.width.into(), event.height.into()));
                }
                Ok(Some(_)) => {}
                Ok(None) => break,
                // The display went away, and the window with it.
                Err(_) => { happened.closed = true; break; }
            }
        }
        // Only the last size matters, and the host's own resizes echo back here.
        happened.resized = happened.resized.filter(|&size| self.size.replace(size) != size);
        happened
    }
}

impl Drop for HostWindow {
    fn drop(&mut self) {
        // Some plug-ins draw from a thread that outlives the call that closes
        // the editor. Its child window is gone once that thread has finished.
        let give_up = Instant::now() + CLOSING;
        while Instant::now() < give_up && self.has_children() {
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = self.connection.destroy_window(self.id);
        let _ = self.connection.sync();
    }
}

fn usable(size: (u32, u32)) -> (u32, u32) { (size.0.clamp(1, MAX_SIDE), size.1.clamp(1, MAX_SIDE)) }

/// Longest a plug-in's waiting events may hold up one frame of the host.
pub(crate) const EVENT_BUDGET: Duration = Duration::from_millis(6);

/// Which of these descriptors can be read, written or have failed, right now.
pub(crate) fn ready(fd: i32, events: i16) -> i16 {
    let mut poll = libc::pollfd { fd, events, revents: 0 };
    // SAFETY: one stack-backed descriptor and no waiting.
    if unsafe { libc::poll(&mut poll, 1, 0) } > 0 { poll.revents } else { 0 }
}

type Handler = unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32;
static PREVIOUS: AtomicUsize = AtomicUsize::new(0);

/// Xlib ends the whole program when any window request fails, unless told not
/// to. Plug-ins share the process, so one stray request in an editor would lose
/// the user's work. Errors still reach a handler installed by someone else, such
/// as winit's. Repeated on every open because a plug-in may install its own.
fn survive_x_errors() {
    unsafe extern "C" fn survive(display: *mut c_void, event: *mut c_void) -> i32 {
        let previous = PREVIOUS.load(Ordering::Acquire);
        if previous == 0 { return 0; }
        // SAFETY: only ever a handler that Xlib returned to us.
        let previous: Handler = unsafe { std::mem::transmute(previous) };
        unsafe { previous(display, event) }
    }
    // SAFETY: the documented signature of XSetErrorHandler. The library is never
    // unloaded, because it keeps the handler.
    unsafe {
        let Ok(library) = libloading::Library::new("libX11.so.6") else { return };
        if let Ok(set) = library.get::<unsafe extern "C" fn(Option<Handler>) -> Option<Handler>>(b"XSetErrorHandler\0") {
            let address = |handler: Option<Handler>| handler.map_or(0, |handler| handler as usize);
            let found = address(set(Some(survive)));
            if found != survive as *const () as usize {
                // Installing nothing restores the fatal default, which the next
                // call returns. That one is not worth passing errors on to.
                set(None);
                let fatal = address(set(Some(survive)));
                PREVIOUS.store(if found == fatal { 0 } else { found }, Ordering::Release);
            }
        }
        std::mem::forget(library);
    }
}
