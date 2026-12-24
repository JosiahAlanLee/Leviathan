// SPDX-License-Identifier: BSD-3-Clause
//! The timers and file descriptors that VST3 editors ask the host for on Linux.
use super::{Frame, *};
use crate::window::{ready, EVENT_BUDGET};
use std::cell::RefCell;
use std::time::{Duration, Instant};
use vst3::Steinberg::Linux::{IEventHandler, IEventHandlerTrait, IRunLoopTrait, ITimerHandler, ITimerHandlerTrait};
pub(super) use vst3::Steinberg::Linux::IRunLoop;

struct Timer {
    handler: ComPtr<ITimerHandler>,
    period: Duration,
    due: Instant,
}

#[derive(Default)]
pub(super) struct RunLoop {
    timers: RefCell<Vec<Timer>>,
    events: RefCell<Vec<(ComPtr<IEventHandler>, i32)>>,
}

impl IRunLoopTrait for Frame {
    unsafe fn registerEventHandler(&self, handler: *mut IEventHandler, fd: i32) -> tresult {
        let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else { return kInvalidArgument };
        self.run_loop.events.borrow_mut().push((handler.to_com_ptr(), fd));
        kResultOk
    }
    unsafe fn unregisterEventHandler(&self, handler: *mut IEventHandler) -> tresult {
        let gone = take(&self.run_loop.events, |(known, _)| known.as_ptr() == handler);
        if gone.is_empty() { kInvalidArgument } else { kResultOk }
    }
    unsafe fn registerTimer(&self, handler: *mut ITimerHandler, milliseconds: u64) -> tresult {
        let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else { return kInvalidArgument };
        let period = Duration::from_millis(milliseconds.clamp(1, 60_000));
        self.run_loop.timers.borrow_mut().push(Timer { handler: handler.to_com_ptr(), period, due: Instant::now() + period });
        kResultOk
    }
    unsafe fn unregisterTimer(&self, handler: *mut ITimerHandler) -> tresult {
        let gone = take(&self.run_loop.timers, |timer| timer.handler.as_ptr() == handler);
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

impl RunLoop {
    /// Handlers may register and unregister from inside their own callbacks, so
    /// nothing stays borrowed during a call and each one is checked just before.
    pub fn run(&self) {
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
