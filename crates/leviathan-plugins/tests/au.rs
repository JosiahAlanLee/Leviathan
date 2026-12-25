// SPDX-License-Identifier: BSD-3-Clause
//! Plays the Audio Units that come with every Mac. No sound device is needed,
//! but the last part opens a window, so this has its own `main` like the VST3
//! editor test. Run it with `-- --ignored`.
#[cfg(not(target_os = "macos"))]
fn main() { println!("skipped: Audio Units only exist on macOS"); }

#[cfg(target_os = "macos")]
fn main() {
    if !std::env::args().any(|arg| arg == "--ignored" || arg == "--include-ignored") {
        println!("skipped: run with -- --ignored");
        return;
    }
    let _app = objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
    for (name, test) in [
        ("units are listed under stable names", mac::units_are_listed_under_stable_names as fn()),
        ("a delay passes audio and keeps its settings", mac::a_delay_passes_audio_and_keeps_its_settings),
        ("curves and CV move a filter", mac::curves_and_cv_move_a_filter),
        ("an instrument starts and stops notes", mac::an_instrument_starts_and_stops_notes),
        ("a unit loads in its own time or is given up", mac::a_unit_loads_in_its_own_time_or_is_given_up),
        ("a window opens and closes", mac::a_window_opens_and_closes),
    ] {
        println!("{name}");
        test();
    }
    println!("ok");
}

#[cfg(target_os = "macos")]
mod mac {
    use leviathan_plugins::{describe, find, format_for_path, Info, Plugin, Stage, Transport, Voice, AU, BLOCK};
    use std::time::{Duration, Instant};

    const RATE: u32 = 48_000;
    const DELAY: &str = "aufx dely appl";
    const LOWPASS: &str = "aufx lpas appl";
    const SYNTH: &str = "aumu dls  appl";

    fn info(id: &str) -> Info {
        let paths = find(&format!("{id}.audiounit"));
        assert_eq!(paths.len(), 1, "{id}");
        assert_eq!(format_for_path(&paths[0]), Some(AU));
        let mut found = describe(&paths[0]).unwrap();
        assert_eq!((found.len(), found[0].id.as_str()), (1, id));
        found.remove(0)
    }

    fn load(id: &str, state: Option<&[u8]>, edits: &[(u32, f64)]) -> (Plugin, Stage) {
        Plugin::load_with_edits(&info(id).path, id, state, edits, RATE, false).unwrap()
    }

    fn retire(mut plugin: Plugin, stage: Stage) {
        assert!(!stage.failed());
        Box::new(stage).retire();
        assert!(plugin.collect_retired(), "owner reclaims the retired stage");
    }

    fn index(plugin: &Plugin, id: u32) -> usize {
        plugin.params().iter().position(|p| p.id.get() == id).unwrap()
    }

    fn at(frame: usize) -> Transport {
        Transport { bpm: 120.0, beat: frame as f64 / 24_000.0, playing: true }
    }

    /// The loudest output, and the frame it came in, after a single click.
    fn click(stage: &mut Stage) -> (usize, f32) {
        let mut loudest = (0, 0.0);
        for frame in 0..RATE as usize / 4 {
            let level = stage.output()[0].abs();
            if level > loudest.1 { loudest = (frame, level); }
            stage.push(if frame == 0 { [1.0; 2] } else { [0.0; 2] }, Transport::default());
        }
        loudest
    }

    /// Average level over some frames of a 12 kHz tone, from frame `start`.
    fn tone(stage: &mut Stage, start: usize, frames: usize, volts: f32) -> f32 {
        let mut sum = 0.0;
        for frame in start..start + frames {
            sum += stage.output()[0].abs();
            let input = [0.5, 0.5, -0.5, -0.5][frame % 4];
            stage.push_with_cv([input; 2], at(frame), volts);
        }
        sum / frames as f32
    }

    pub fn units_are_listed_under_stable_names() {
        let delay = info(DELAY);
        assert_eq!((delay.format.as_str(), delay.vendor.as_str(), delay.name.as_str()), (AU, "Apple", "AUDelay"));
        assert!(delay.effect && !delay.instrument);
        let synth = info(SYNTH);
        assert!(synth.instrument && !synth.effect);
        assert!(find("aufx none none.audiounit").is_empty());
        assert!(Plugin::load("aufx none none.audiounit".as_ref(), "aufx none none", None, RATE, false).is_err());
    }

    pub fn a_delay_passes_audio_and_keeps_its_settings() {
        let (mut plugin, mut stage) = load(DELAY, None, &[]);
        assert_eq!((plugin.latency(), stage.latency()), (BLOCK as u32, BLOCK as u32));
        assert!(!plugin.takes_notes() && !stage.takes_notes());
        // The documented IDs: 0 is the wet/dry mix, 1 the time, 2 the feedback.
        let [mix, time, feedback] = [0, 1, 2].map(|id| index(&plugin, id));
        let param = plugin.params()[mix].clone();
        assert_eq!((param.min, param.max, param.read_only, param.modulatable), (0.0, 100.0, false, true));
        assert!(plugin.value_text(mix, 50.0).unwrap().starts_with("50"));

        // Dry, only this host's block of delay is left.
        assert!(plugin.set(mix, 0.0) && plugin.set(feedback, 0.0) && plugin.set(time, 0.02));
        for _ in 0..RATE { stage.push([0.0; 2], Transport::default()); }
        let (frame, level) = click(&mut stage);
        assert_eq!(frame, BLOCK);
        assert!((level - 1.0).abs() < 0.05, "dry level {level}");
        assert!(plugin.set(mix, 100.0));
        for _ in 0..RATE { stage.push([0.0; 2], Transport::default()); }
        let (frame, level) = click(&mut stage);
        assert!(frame.abs_diff(BLOCK + 960) <= 16 && level > 0.1, "wet {level} at {frame}");

        // A seek throws the echo away.
        stage.push([1.0; 2], Transport::default());
        for _ in 0..BLOCK { stage.push([0.0; 2], Transport::default()); }
        stage.reset();
        for _ in 0..4_000 {
            stage.push([0.0; 2], Transport::default());
            assert!(stage.output()[0].abs() < 1e-4);
        }

        let (state, edits) = plugin.snapshot().unwrap();
        assert!(state.as_ref().is_some_and(|state| state.starts_with(b"bplist00")));
        assert!(edits.is_empty(), "played edits are part of the state");
        retire(plugin, stage);
        let (mut plugin, stage) = load(DELAY, state.as_deref(), &[(0, 25.0)]);
        assert!((plugin.value(time).unwrap() - 0.02).abs() < 1e-6);
        assert_eq!(plugin.value(mix), Some(25.0), "an edit goes on top of the state");
        retire(plugin, stage);
        assert!(Plugin::load(&info(DELAY).path, DELAY, Some(b"nonsense"), RATE, false).is_err());
    }

    pub fn curves_and_cv_move_a_filter() {
        let (mut plugin, mut stage) = load(LOWPASS, None, &[]);
        let cutoff = index(&plugin, 0);
        let param = plugin.params()[cutoff].clone();
        assert!(plugin.set(cutoff, 15_000.0));
        let second = RATE as usize;
        tone(&mut stage, 0, second / 4, 0.0);
        let open = tone(&mut stage, 0, second / 4, 0.0);

        assert!(plugin.modulate(Some((0, -1.0))));
        tone(&mut stage, 0, second / 4, 10.0);
        let closed = tone(&mut stage, 0, second / 4, 10.0);
        assert!(closed < open * 0.1, "CV closed it from {open} to {closed}");
        assert_eq!(plugin.value(cutoff), Some(15_000.0), "the knob stays where it was");
        assert_eq!(plugin.snapshot().unwrap().1, [(0, 15_000.0)], "and is saved there");
        assert!(plugin.modulate(None));
        tone(&mut stage, 0, second / 4, 10.0);
        let again = tone(&mut stage, 0, second / 4, 10.0);
        assert!((again - open).abs() < open * 0.05, "unplugged: {again}, not {open}");
        assert_eq!(plugin.value(cutoff), Some(15_000.0));
        assert!(plugin.snapshot().unwrap().1.is_empty());

        // A curve that closes it just after beat 1, in the middle of a block.
        stage.add_curve(param.id, vec![(0.0, 15_000.0), (1.001, 20.0)]).unwrap();
        tone(&mut stage, 0, second / 4, 0.0);
        let before = tone(&mut stage, second / 4, second / 8, 0.0);
        tone(&mut stage, second * 3 / 8, second / 4, 0.0);
        let after = tone(&mut stage, second * 5 / 8, second / 4, 0.0);
        assert!(before > open * 0.9 && after < open * 0.1, "curve: {before} then {after}");
        assert_eq!(plugin.value(cutoff), Some(20.0));
        assert_eq!(plugin.editor_change(), None, "automation is not a move of the knob");
        retire(plugin, stage);
    }

    pub fn an_instrument_starts_and_stops_notes() {
        let (plugin, mut stage) = load(SYNTH, None, &[]);
        assert!(plugin.takes_notes() && stage.takes_notes());
        let on = Voice { pitch_v: 0.0, gate: true, velocity_v: 8.0, retrigger: false };
        let peak = |stage: &mut Stage, voice: Voice, seconds: f32| {
            let mut peak = 0.0_f32;
            for _ in 0..(seconds * RATE as f32) as usize {
                peak = peak.max(stage.output()[0].abs()).max(stage.output()[1].abs());
                stage.play(1, voice);
                stage.push([0.0; 2], Transport::default());
            }
            peak
        };
        assert!(peak(&mut stage, Voice::default(), 0.5) < 1e-4, "silent until it is played");
        let loud = peak(&mut stage, on, 0.5);
        assert!(loud > 0.005, "a note sounds: {loud}");
        peak(&mut stage, Voice::default(), 4.0);
        let rest = peak(&mut stage, Voice::default(), 0.5);
        assert!(rest < loud * 0.02, "the note ends: {rest} after {loud}");
        // A seek lets go of a key that is still held.
        assert!(peak(&mut stage, on, 0.5) > 0.005);
        stage.reset();
        peak(&mut stage, Voice::default(), 4.0);
        let rest = peak(&mut stage, Voice::default(), 0.5);
        assert!(rest < loud * 0.02, "a seek ends the note: {rest}");
        retire(plugin, stage);
    }

    pub fn a_unit_loads_in_its_own_time_or_is_given_up() {
        // Apple's delay does not insist on this, but goes through the same steps.
        let start = |state: Option<&[u8]>| Plugin::start_audio_unit_later(DELAY, state, &[(0, 0.0)], RATE).unwrap();
        // As the app does it: a look now and then, with events in between.
        let mut loading = start(None);
        let deadline = Instant::now() + Duration::from_secs(60);
        let (mut plugin, mut stage) = loop {
            if let Some(loaded) = loading.poll() { break loaded.unwrap(); }
            assert!(Instant::now() < deadline, "neither loaded nor timed out");
            run_events();
        };
        let [mix, feedback] = [0, 2].map(|id| index(&plugin, id));
        assert_eq!(plugin.value(mix), Some(0.0));
        assert!(plugin.set(feedback, 25.0));
        for _ in 0..RATE { stage.push([0.0; 2], Transport::default()); }
        let (frame, level) = click(&mut stage);
        assert!(frame == BLOCK && (level - 1.0).abs() < 0.05, "dry {level} at {frame}");
        let (state, _) = plugin.snapshot().unwrap();
        retire(plugin, stage);

        // As an export does it: the main thread waits.
        let (mut plugin, stage) = start(state.as_deref()).wait().unwrap();
        assert_eq!(plugin.value(feedback), Some(25.0));
        retire(plugin, stage);
        assert!(start(Some(b"nonsense")).wait().is_err());

        // Given up at once. It arrives, and goes, while events run.
        drop(start(None));
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until { run_events(); }
        assert!(Plugin::start_audio_unit_later("aufx none none", None, &[], RATE).is_err());
    }

    fn run_events() {
        use objc2_core_foundation::{kCFRunLoopDefaultMode, CFRunLoop};
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.002, false);
    }

    pub fn a_window_opens_and_closes() {
        for id in [DELAY, SYNTH] {
            let (mut plugin, stage) = load(id, None, &[]);
            assert!(plugin.has_editor());
            for _ in 0..2 {
                plugin.open_editor("Test unit").expect("open the window");
                for _ in 0..50 {
                    run_events();
                    plugin.idle();
                    assert!(plugin.editor_open());
                }
                plugin.close_editor();
                assert!(!plugin.editor_open());
            }
            plugin.open_editor("Test unit").unwrap();
            let app = objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
            app.windows().iter().find(|window| window.title().to_string() == "Test unit" && window.isVisible())
                .unwrap().performClose(None);
            let deadline = Instant::now() + Duration::from_secs(5);
            while plugin.editor_open() {
                assert!(Instant::now() < deadline, "the close button did nothing");
                run_events();
                plugin.idle();
            }
            // Dropping the unit with its window still open must be safe too.
            plugin.open_editor("Test unit").unwrap();
            retire(plugin, stage);
        }
    }
}
