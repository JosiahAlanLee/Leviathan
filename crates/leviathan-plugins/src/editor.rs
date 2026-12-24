//! Linux CLAP event pump. Run only on the instance's owner thread.
use super::*;
use clack_extensions::{gui::*, posix_fd::*, timer::*};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Pump {
    timers: Mutex<Vec<(u32, Duration, Instant)>>,
    fds: Mutex<BTreeMap<i32, FdFlags>>,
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
    fn request_resize(&self, _: GuiSize) -> Result<(), HostError> {
        Err(HostError::Message("Fixed Canvas slot"))
    }
    fn request_show(&self) -> Result<(), HostError> {
        Err(HostError::Message("Use Canvas"))
    }
    fn request_hide(&self) -> Result<(), HostError> {
        Err(HostError::Message("Use Canvas"))
    }
    fn closed(&self, _: bool) {}
}
impl Plugin {
    pub fn attach_editor(&mut self, parent: u64, stage: &mut ClapStage) -> Result<(u32, u32), String> {
        if parent == 0 || self.editor {
            return Err("Invalid editor slot".into());
        }
        let h = self.instance.plugin_handle();
        let gui = h.get_extension::<PluginGui>().ok_or("No native editor")?;
        let cfg = GuiConfiguration {
            api_type: GuiApiType::X11,
            is_floating: false,
        };
        if !gui.is_api_supported(&h, cfg) {
            return Err("X11 embedding unsupported".into());
        }
        gui.create(&h, cfg).map_err(|e| e.to_string())?;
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
            let (tx, feedback) = rtrb::RingBuffer::new(QUEUE);
            let mut per_voice: Vec<_> = self.params.iter().filter(|p| p.per_voice)
                .map(|p| p.id.get()).collect();
            per_voice.sort_unstable();
            stage.feedback = Some(crate::stage::Feedback { tx, beat: 0., per_voice });
            self.feedback = Some(feedback);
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
        if let Some(ext) = h.get_extension::<PluginPosixFd>() {
            let fds = pump.fds.lock().unwrap().clone();
            for (fd, flags) in fds {
                let mut p = libc::pollfd {
                    fd,
                    events: 0,
                    revents: 0,
                };
                if flags.contains(FdFlags::READ) {
                    p.events |= libc::POLLIN;
                }
                if flags.contains(FdFlags::WRITE) {
                    p.events |= libc::POLLOUT;
                }
                // One stack-backed poll descriptor, nonblocking.
                if unsafe { libc::poll(&mut p, 1, 0) } > 0 {
                    let mut ready = FdFlags::empty();
                    if p.revents & libc::POLLIN != 0 {
                        ready |= FdFlags::READ;
                    }
                    if p.revents & libc::POLLOUT != 0 {
                        ready |= FdFlags::WRITE;
                    }
                    if p.revents & (libc::POLLERR | libc::POLLHUP) != 0 {
                        ready |= FdFlags::ERROR;
                    }
                    if !ready.is_empty() {
                        ext.on_fd(&h, fd, ready)
                    }
                }
            }
        }
    }
}
impl Drop for Plugin {
    fn drop(&mut self) {
        if self.editor {
            let h = self.instance.plugin_handle();
            if let Some(gui) = h.get_extension::<PluginGui>() {
                let _ = gui.hide(&h);
                gui.destroy(&h);
            }
        }
    }
}
