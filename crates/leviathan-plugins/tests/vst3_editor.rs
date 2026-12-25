// SPDX-License-Identifier: BSD-3-Clause
//! Needs a desktop: on Linux an X display, which CI provides a virtual one for.
//! macOS only opens windows on the main thread, so this has its own `main`.
//! Run it with `-- --ignored`, like the other tests that need the test plug-in.
use leviathan_plugins::{describe, Plugin, Transport, BLOCK};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// What the interface's event loop does for plug-in windows between frames.
/// X11 editors run on `idle` alone.
#[cfg(target_os = "linux")]
fn run_events() { std::thread::sleep(Duration::from_millis(2)); }
#[cfg(windows)]
fn run_events() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, TranslateMessage, PM_REMOVE};
    std::thread::sleep(Duration::from_millis(2));
    unsafe {
        let mut message = std::mem::zeroed();
        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}
#[cfg(target_os = "macos")]
fn run_events() {
    use objc2_core_foundation::{kCFRunLoopDefaultMode, CFRunLoop};
    // The real event loop also empties the autorelease pool every time round.
    objc2::rc::autoreleasepool(|_| CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.002, false));
}

/// Click the close button of the open window.
#[cfg(windows)]
fn click_close() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
    let title: Vec<u16> = "Test editor\0".encode_utf16().collect();
    unsafe {
        let window = FindWindowW(std::ptr::null(), title.as_ptr());
        assert!(!window.is_null());
        PostMessageW(window, WM_CLOSE, 0, 0);
    }
}
#[cfg(target_os = "macos")]
fn click_close() {
    let app = objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
    // Windows closed earlier can stay listed until AppKit lets go of them.
    let windows: Vec<_> = app.windows().iter().filter(|window| window.title().to_string() == "Test editor").collect();
    println!("{} windows, visible: {:?}", windows.len(), windows.iter().map(|window| window.isVisible()).collect::<Vec<_>>());
    windows.iter().find(|window| window.isVisible()).expect("a visible window").performClose(None);
}

fn main() {
    if !std::env::args().any(|arg| arg == "--ignored" || arg == "--include-ignored") {
        println!("skipped: run with -- --ignored");
        return;
    }
    #[cfg(target_os = "macos")]
    let _app = objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
    an_editor_runs_on_the_host_loop_and_its_knob_reaches_the_audio();
    println!("ok");
}

fn an_editor_runs_on_the_host_loop_and_its_knob_reaches_the_audio() {
    let path = PathBuf::from(std::env::var_os("LEVIATHAN_VST3_TEST_PLUGIN").expect("path of the test effect"));
    let class = describe(&path).unwrap().remove(1);
    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false).unwrap();
    assert!(plugin.has_editor());
    for opening in 0..2 {
        assert!(plugin.set(0, 0.75));
        plugin.open_editor("Test editor").expect("open the editor");
        assert!(plugin.editor_open());
        // The effect edits its own knob only after a timer and a resize worked.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut dirty = false;
        while plugin.value(0) != Some(0.25) {
            assert!(Instant::now() < deadline, "the editor never moved its knob");
            run_events();
            dirty |= plugin.idle();
        }
        assert!(dirty, "opening {opening} reported the change");
        // One UI tick delivered a whole gesture from a drawing thread.
        // Process without any further UI ticks, including a final output block.
        for block in 0..4 {
            let beat = 2.25 + block as f64 / 128.;
            for _ in 0..BLOCK {
                stage.push([4.0, 4.0], Transport { beat, playing: true, bpm: 120. });
            }
        }
        let id = plugin.params()[0].id.get();
        for (i, value) in [0.625, 0.5, 0.25].into_iter().enumerate() {
            assert_eq!(plugin.editor_change(), Some((2.25 + i as f64 / 128., id, value)));
        }
        assert_eq!(plugin.editor_change(), None, "host writes must not echo");
        assert_eq!(stage.output(), [1.0, 0.5], "the audio follows the editor");
        assert!(plugin.snapshot().unwrap().1.is_empty());
        plugin.close_editor();
        assert!(!plugin.editor_open());
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        plugin.open_editor("Test editor").unwrap();
        click_close();
        let deadline = Instant::now() + Duration::from_secs(5);
        while plugin.editor_open() {
            assert!(Instant::now() < deadline, "the close button did nothing");
            run_events();
            plugin.idle();
        }
    }
    // Dropping the plugin with its window still open must be safe too.
    plugin.open_editor("Test editor").unwrap();
    Box::new(stage).retire();
    assert!(plugin.collect_retired());
}
