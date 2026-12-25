// SPDX-License-Identifier: BSD-3-Clause
//! Plugins that the system creates in its own time, and the wait for them.
use crate::{Plugin, Stage};
use std::time::Duration;

/// What starting to load a plugin gives.
pub enum Load {
    Ready(Plugin, Stage),
    Later(Loading),
}

type Loaded = Result<(Plugin, Stage), String>;

/// A plugin on its way. Dropping this gives it up, whenever it arrives.
pub struct Loading(Box<dyn FnMut() -> Option<Loaded>>);

impl Loading {
    #[cfg(any(target_os = "macos", feature = "test-plugin"))]
    pub fn new(poll: impl FnMut() -> Option<Loaded> + 'static) -> Self { Self(Box::new(poll)) }

    /// The outcome, once there is one: a plugin, a failure or a timeout. Call it
    /// now and then on the thread that will own the plugin, until it answers.
    pub fn poll(&mut self) -> Option<Loaded> { (self.0)() }

    /// For a render, which has nothing else to do. Blocks the calling thread,
    /// but on macOS keeps the main thread's system work going.
    pub fn wait(mut self) -> Loaded {
        loop {
            if let Some(loaded) = self.poll() { return loaded; }
            rest();
        }
    }
}

/// Apple warns that a main thread that just blocks here can deadlock, as the
/// system may need it to finish. So let its run loop do whatever is due.
#[cfg(target_os = "macos")]
fn rest() {
    use objc2_core_foundation::{CFRunLoop, CFRunLoopRunResult, CFString};
    if objc2::MainThreadMarker::new().is_some() {
        // A common mode gets the system's work, main queue included. The default
        // mode would too, but there winit also delivers the events it held back,
        // and panics if the app is still busy with one, such as a click on Export.
        let mode = CFString::from_static_str("LeviathanPluginLoading");
        if let Some(main) = CFRunLoop::main() { main.add_common_mode(Some(&mode)); }
        if CFRunLoop::run_in_mode(Some(&mode), 0.01, true) != CFRunLoopRunResult::Finished { return; }
        // It had nothing to watch and came straight back.
    }
    std::thread::sleep(Duration::from_millis(1));
}
#[cfg(not(target_os = "macos"))]
fn rest() { std::thread::sleep(Duration::from_millis(1)); }

#[cfg(target_os = "macos")]
pub(crate) use handover::{pair, Pending};

/// One value handed from whichever thread the system picks to the one waiting.
#[cfg(any(target_os = "macos", test))]
mod handover {
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::time::{Duration, Instant};

    enum Slot<T> {
        Waiting,
        Done(Result<T, String>),
        /// Collected, given up or timed out.
        Closed,
    }

    fn lock<T>(slot: &Mutex<Slot<T>>) -> MutexGuard<'_, Slot<T>> { slot.lock().unwrap_or_else(PoisonError::into_inner) }

    pub(crate) struct Pending<T> {
        slot: Arc<Mutex<Slot<T>>>,
        deadline: Instant,
        limit: Duration,
    }

    pub(crate) struct Completion<T>(Arc<Mutex<Slot<T>>>);

    pub(crate) fn pair<T>(limit: Duration) -> (Completion<T>, Pending<T>) {
        let slot = Arc::new(Mutex::new(Slot::Waiting));
        (Completion(Arc::clone(&slot)), Pending { slot, deadline: Instant::now() + limit, limit })
    }

    impl<T> Completion<T> {
        /// Hand over the outcome. If nobody waits for it any more, a value comes
        /// back for the caller to dispose of.
        pub fn finish(&self, outcome: Result<T, String>) -> Option<T> {
            let mut slot = lock(&self.0);
            if matches!(*slot, Slot::Waiting) {
                *slot = Slot::Done(outcome);
                return None;
            }
            outcome.ok()
        }
    }

    impl<T> Pending<T> {
        /// Gives the outcome once.
        pub fn poll(&mut self) -> Option<Result<T, String>> {
            let mut slot = lock(&self.slot);
            match std::mem::replace(&mut *slot, Slot::Closed) {
                Slot::Done(outcome) => Some(outcome),
                Slot::Waiting if Instant::now() < self.deadline => {
                    *slot = Slot::Waiting;
                    None
                }
                Slot::Waiting => Some(Err(format!("it was still not ready after {} seconds", self.limit.as_secs()))),
                Slot::Closed => None,
            }
        }
    }

    impl<T> Drop for Pending<T> {
        fn drop(&mut self) {
            // Out of the lock first: disposing of a plugin runs its code.
            let unclaimed = std::mem::replace(&mut *lock(&self.slot), Slot::Closed);
            drop(unclaimed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::handover::pair;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const LONG: Duration = Duration::from_secs(600);

    /// Stands in for an instance, and counts the times one is disposed of.
    #[derive(Debug)]
    struct Fake(Arc<AtomicUsize>);
    impl Drop for Fake {
        fn drop(&mut self) { self.0.fetch_add(1, Ordering::Relaxed); }
    }

    #[test]
    fn a_result_from_another_thread_is_collected_once() {
        let disposed = Arc::new(AtomicUsize::new(0));
        let (completion, mut pending) = pair(LONG);
        assert!(pending.poll().is_none());
        let fake = Fake(Arc::clone(&disposed));
        assert!(std::thread::spawn(move || completion.finish(Ok(fake))).join().unwrap().is_none());
        let fake = pending.poll().unwrap().unwrap();
        assert!(pending.poll().is_none());
        drop(pending);
        assert_eq!(disposed.load(Ordering::Relaxed), 0, "it belongs to the caller now");
        drop(fake);
        assert_eq!(disposed.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_failure_is_passed_on() {
        let (completion, mut pending) = pair::<Fake>(LONG);
        assert!(completion.finish(Err("no".into())).is_none());
        assert_eq!(pending.poll().unwrap().unwrap_err(), "no");
    }

    #[test]
    fn giving_up_disposes_of_it_whether_it_arrives_before_or_after() {
        let disposed = Arc::new(AtomicUsize::new(0));
        let (completion, pending) = pair(LONG);
        assert!(completion.finish(Ok(Fake(Arc::clone(&disposed)))).is_none());
        drop(pending);
        assert_eq!(disposed.load(Ordering::Relaxed), 1);

        let (completion, pending) = pair(LONG);
        drop(pending);
        let late = completion.finish(Ok(Fake(Arc::clone(&disposed))));
        assert!(late.is_some(), "handed back to dispose of");
        assert!(completion.finish(Err("late".into())).is_none());
    }

    #[test]
    fn a_timeout_is_an_error_and_what_comes_later_is_handed_back() {
        let (completion, mut pending) = pair(Duration::ZERO);
        assert!(pending.poll().unwrap().unwrap_err().contains("not ready after 0 seconds"));
        assert!(completion.finish(Ok(Fake(Arc::default()))).is_some());
        // What is already there counts, however late the look.
        let (completion, mut pending) = pair(Duration::ZERO);
        completion.finish(Ok(Fake(Arc::default())));
        assert!(pending.poll().unwrap().is_ok());
    }

    #[test]
    fn a_render_waits_for_the_plugin() {
        let mut looks = 0;
        let loading = Loading::new(move || {
            looks += 1;
            (looks == 5).then(|| Ok(crate::load_test_gain(None)))
        });
        let (plugin, stage) = loading.wait().ok().unwrap();
        assert!(!plugin.params().is_empty());
        drop(stage);
        assert!(Loading::new(|| Some(Err("no".into()))).wait().is_err());
    }
}
