//! CLAP editors and their timers. Run only on the instance's owner thread.
use super::*;
use clack_extensions::{gui::*, timer::*};
#[cfg(target_os = "linux")]
use clack_extensions::posix_fd::*;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

const EMBEDDED: GuiConfiguration = GuiConfiguration {
    api_type: if cfg!(windows) { GuiApiType::WIN32 } else if cfg!(target_os = "macos") { GuiApiType::COCOA } else { GuiApiType::X11 },
    is_floating: false,
};

/// # Safety
/// `parent` must be a window of the `EMBEDDED` type that outlives the editor.
unsafe fn embed<'a>(parent: *mut std::ffi::c_void) -> Window<'static, 'a> {
    #[cfg(windows)]
    return unsafe { Window::from_win32_hwnd(parent) };
    #[cfg(target_os = "macos")]
    return unsafe { Window::from_cocoa_nsview(parent) };
    #[cfg(not(any(windows, target_os = "macos")))]
    Window::from_x11_handle(parent as usize as _)
}

#[derive(Default)]
pub(super) struct Pump {
    timers: Mutex<Vec<(u32, Duration, Instant)>>,
    #[cfg(target_os = "linux")]
    fds: Mutex<BTreeMap<i32, FdFlags>>,
    /// Set while the editor has a window of its own, which can change size.
    windowed: AtomicBool,
    resize: Mutex<Option<(u32, u32)>>,
    closed: AtomicBool,
}
impl HostTimerImpl for Main {
    fn register_timer(&self, ms: u32) -> Result<TimerId, HostError> {
        let mut t = self.requests.pump.timers.lock().unwrap();
        let id = t.iter().map(|x| x.0).max().unwrap_or(0) + 1;
        t.push((id, Duration::from_millis(ms.max(1) as u64), Instant::now()));
        Ok(TimerId(id))
    }
    fn unregister_timer(&self, id: TimerId) -> Result<(), HostError> {
        self.requests
            .pump
            .timers
            .lock()
            .unwrap()
            .retain(|x| x.0 != id.0);
        Ok(())
    }
}
#[cfg(target_os = "linux")]
impl HostPosixFdImpl for Main {
    fn register_fd(&self, fd: i32, flags: FdFlags) -> Result<(), HostError> {
        self.requests.pump.fds.lock().unwrap().insert(fd, flags);
        Ok(())
    }
    fn modify_fd(&self, fd: i32, flags: FdFlags) -> Result<(), HostError> {
        self.register_fd(fd, flags)
    }
    fn unregister_fd(&self, fd: i32) -> Result<(), HostError> {
        self.requests.pump.fds.lock().unwrap().remove(&fd);
        Ok(())
    }
}
impl HostGuiImpl for Shared {
    fn resize_hints_changed(&self) {}
    fn request_resize(&self, size: GuiSize) -> Result<(), HostError> {
        let pump = &self.requests.pump;
        if !pump.windowed.load(Ordering::Acquire) {
            return Err(HostError::Message("Fixed Canvas slot"));
        }
        *pump.resize.lock().unwrap() = Some((size.width, size.height));
        Ok(())
    }
    fn request_show(&self) -> Result<(), HostError> {
        Err(HostError::Message("Use Canvas"))
    }
    fn request_hide(&self) -> Result<(), HostError> {
        Err(HostError::Message("Use Canvas"))
    }
    fn closed(&self, _: bool) { self.requests.pump.closed.store(true, Ordering::Release); }
}
impl Plugin {
    pub fn has_editor(&mut self) -> bool {
        if !crate::window::AVAILABLE { return false; }
        let h = self.instance.plugin_handle();
        h.get_extension::<PluginGui>().is_some_and(|gui| gui.is_api_supported(&h, EMBEDDED))
    }

    /// Open the editor in a window of its own, sized to fit it.
    pub fn open_editor(&mut self, title: &str) -> Result<(), String> {
        if self.editor { return Ok(()); }
        let h = self.instance.plugin_handle();
        let gui = h.get_extension::<PluginGui>().ok_or("this plug-in has no window of its own")?;
        if !gui.is_api_supported(&h, EMBEDDED) {
            return Err("this plug-in's window does not work on this system".into());
        }
        let pump = &self.requests.pump;
        pump.closed.store(false, Ordering::Release);
        *pump.resize.lock().unwrap() = None;
        gui.create(&h, EMBEDDED).map_err(|e| e.to_string())?;
        pump.windowed.store(true, Ordering::Release);
        let result = (|| {
            // Only where sizes are in pixels. The plug-in may know better.
            if let Some(scale) = crate::window::HostWindow::scale() { let _ = gui.set_scale(&h, scale); }
            let size = gui.get_size(&h).map_or((640, 480), |size| (size.width, size.height));
            let window = crate::window::HostWindow::open(title, size, gui.can_resize(&h))?;
            // `close_editor` destroys the editor before this window.
            unsafe { gui.set_parent(&h, embed(window.parent())) }.map_err(|e| e.to_string())?;
            // Embedded editors are often visible already and refuse this.
            let _ = gui.show(&h);
            Ok(window)
        })();
        match result {
            Ok(window) => {
                self.window = Some(window);
                self.editor = true;
                Ok(())
            }
            Err(error) => {
                gui.destroy(&h);
                self.requests.pump.windowed.store(false, Ordering::Release);
                Err(error)
            }
        }
    }

    pub fn editor_open(&self) -> bool { self.window.is_some() }

    pub fn close_editor(&mut self) {
        if !std::mem::take(&mut self.editor) { return; }
        let window = self.window.take();
        if let Some(window) = &window { window.hide(|| self.pump()); }
        let h = self.instance.plugin_handle();
        if let Some(gui) = h.get_extension::<PluginGui>() {
            let _ = gui.hide(&h);
            gui.destroy(&h);
        }
        self.requests.pump.windowed.store(false, Ordering::Release);
    }

    pub(super) fn follow_window(&mut self) {
        let Some(window) = &self.window else { return };
        let happened = window.poll();
        let pump = &self.requests.pump;
        if happened.closed || pump.closed.swap(false, Ordering::AcqRel) {
            self.close_editor();
            return;
        }
        let asked = pump.resize.lock().unwrap().take();
        if let Some(size) = asked { window.resize(size); }
        let h = self.instance.plugin_handle();
        if let (Some((width, height)), None, Some(gui)) = (happened.resized, asked, h.get_extension::<PluginGui>()) {
            let size = GuiSize { width, height };
            let _ = gui.set_size(&h, gui.adjust_size(&h, size).unwrap_or(size));
        }
    }

    #[cfg(target_os = "linux")]
    pub fn attach_editor(&mut self, parent: u64, _stage: &mut ClapStage) -> Result<(u32, u32), String> {
        if parent == 0 || self.editor {
            return Err("Invalid editor slot".into());
        }
        let h = self.instance.plugin_handle();
        let gui = h.get_extension::<PluginGui>().ok_or("No native editor")?;
        if !gui.is_api_supported(&h, EMBEDDED) {
            return Err("X11 embedding unsupported".into());
        }
        gui.create(&h, EMBEDDED).map_err(|e| e.to_string())?;
        let result = (|| {
            let size = gui.get_size(&h).ok_or("No initial editor size")?;
            // The dedicated Canvas launcher owns the mapped X11 child for this session.
            unsafe { gui.set_parent(&h, Window::from_x11_handle(parent as _)) }
                .map_err(|e| e.to_string())?;
            gui.show(&h).map_err(|e| e.to_string())?;
            Ok((size.width, size.height))
        })();
        if result.is_err() {
            gui.destroy(&h)
        } else {
            self.editor = true;
        }
        result
    }
    pub(super) fn pump(&mut self) {
        let h = self.instance.plugin_handle();
        let pump = &self.requests.pump;
        if let Some(ext) = h.get_extension::<PluginTimer>() {
            let mut due = Vec::new();
            for (id, period, last) in pump.timers.lock().unwrap().iter_mut() {
                if last.elapsed() >= *period {
                    *last = Instant::now();
                    due.push(*id)
                }
            }
            for id in due {
                ext.on_timer(&h, TimerId(id));
            }
        }
        #[cfg(target_os = "linux")]
        if let Some(ext) = h.get_extension::<PluginPosixFd>() {
            // Until all are quiet: some toolkits take one event per call.
            let give_up = Instant::now() + crate::window::EVENT_BUDGET;
            loop {
                let mut quiet = true;
                let fds = pump.fds.lock().unwrap().clone();
                for (fd, flags) in fds {
                    if !pump.fds.lock().unwrap().contains_key(&fd) { continue; }
                    let mut events = 0;
                    if flags.contains(FdFlags::READ) { events |= libc::POLLIN; }
                    if flags.contains(FdFlags::WRITE) { events |= libc::POLLOUT; }
                    let found = crate::window::ready(fd, events);
                    let mut ready = FdFlags::empty();
                    if found & libc::POLLIN != 0 {
                        ready |= FdFlags::READ;
                        // Being writable is the normal state, and not worth waiting on.
                        quiet = false;
                    }
                    if found & libc::POLLOUT != 0 { ready |= FdFlags::WRITE; }
                    if found & (libc::POLLERR | libc::POLLHUP) != 0 { ready |= FdFlags::ERROR; }
                    if !ready.is_empty() { ext.on_fd(&h, fd, ready); }
                }
                if quiet || Instant::now() >= give_up { break; }
            }
        }
    }
}
impl Drop for Plugin {
    fn drop(&mut self) {
        self.close_editor();
    }
}
