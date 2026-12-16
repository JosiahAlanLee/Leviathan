# Physical testing checklist

Use a copy of [First Session](../examples/first-session.leviathan.json). Start with the first three checks on the computer alone. Run the other sections independently as devices become available. A controller, firmware change or finished modular case is unnecessary for the first pass.

All boxes start open. Mark a pass only after observing the result on the named build and device. Record failures and blocked checks in the log. A CI build, simulated pointer input, offline clock or exported movie can help isolate a failure but leaves the physical check open.

## First pass at the desk

- [ ] **D1 · Tracker readability.** On the smallest display you intend to use, put a lock, engine override, probability, three hits, a nudge and a fill condition on one note. Check that all six marks fit. Hover without moving the selection, open the key and switch Indicators off and on. The note and velocity should stay unchanged.
- [ ] **D2 · Which setting wins?** Use a working audio output. On a copy of a kick pattern, set lane decay to 0.500. Leave morph snapshots empty. Assign C1 to that lane's first macro and set 0.250 at row 00. Put a decay lock of 0.875 on the first kick and leave the next kick unlocked. Open [Parameter provenance](UI_SPEC.md#trace-a-parameter). In Playback expect 0.875 at the first kick and 0.250 at the next. Listen for the decay change. Move the cursor back to the first kick during playback. Selected step should still read 0.875. Check that opening the panel causes no audible interruption.
- [ ] **D3 · Morph and pan.** Give A a full-depth 0.600 assignment on that macro and leave B empty. Move the fader slowly from A to B. On unlocked hits expect 0.600 to 0.250 after settling. The locked hit stays at 0.875. Set the lane pan left and add a centered pan lock on one note. Choose Mixer · Pan and confirm that zero wins on the locked hit. Listen on both channels.
- [ ] **D4 · Signal trace.** In a disposable project open Patch Studio and load **Starter Patches → OTIS × Séance Spectral Byte Feedback**. Select lane 5 and expand [Signal trace](UI_SPEC.md#trace-a-signal) in the step editor. Expect one Out, three Loop and two In cables. Highlight the lane, switch to lane 2 and check that the six cables dim. Select the register module and choose its module trace. Check legibility in the split view and a detached window. Switch tracing off and verify that the patch wiring and undo history are unchanged.
- [ ] **D5 · Live cable activity.** With a working audio output and the D4 patch, play spaced notes on lane 5. Watch the input to Séance and listen to the return. Confirm that the white dot lights on a hit and clears after the source goes quiet. Check the [trace labels](UI_SPEC.md#read-live-cable-activity) for the register and lookup. Compare a held byte with a clocked one. Disable the graph and expect **Wiring only**. Rewire a cable to a quiet source and verify that the old indication clears. Repeat at the stage buffer size and record any dropouts or hard-to-see indicators.

- [ ] **D6 · Macro units.** Follow [Read macro units](UI_SPEC.md#read-macro-units) on the smallest intended display. Check both FS77 frequencies in the tooltip and step summary. Compare the lane base and locked result in Parameter provenance. Clear the lock, save and reopen. Confirm that the lane still reads 0.42 and that narrow bars leave the numeric editor usable.

## Devices, one at a time

- [ ] **A1 · Interface and monitoring.** Record the interface, driver, sample rate, buffer and output pair. Play an isolated left hit, right hit and centered hit. Check the recording, house feed and performer headphones separately. Send one hit to a long delay and verify that the performer can hear and time a response to the return. Record any missing or swapped channel.
- [ ] **A2 · Modular return.** If using ADAT, note the clock master and channel map. With feedback routes muted, bring up one known external audio return at a time. Confirm the intended meter responds, adjacent channels remain quiet and monitoring is free of clicks or doubled paths.
- [ ] **T1 · Touch.** On an [Android preview](ANDROID_PREVIEW.md) phone or tablet, record model and orientation. Tap a note near the right edge, open the summary and scroll the key. Find the parameter picker in the voice editor. Confirm that scrolling the panel and closing a popup do not change the step. Repeat in the other orientation and check both audio channels.
- [ ] **L1 · Original Launchpad.** Follow the [MK1 setup](PERFORMANCE.md). Select only the controller for LED output. Queue pattern 01 while 00 plays. Confirm flashing amber, then green at the audible boundary. Try mute, solo, Fill, morph and pause without a keyboard. Disconnect and reselect the port. Check that there are no delayed launches or stray synth notes.
- [ ] **M1 · External MIDI.** Follow [MIDI output](MIDI_OUTPUT.md) with a single clock master. Start, pause, resume, mute a sustained lane and stop. Check the receiving instrument for hanging notes or doubled attacks. Record clock drift or offset over a full song. Test incoming clock separately with outgoing clock disabled.
- [ ] **J1 · DJ controller discovery.** Record model, MIDI mode and port. Use [MIDI → Activity monitor](MIDI_OUTPUT.md#identify-a-jog-wheel) and **Hold history** to inspect slow and fast turns in both directions, touch, release and shift. Save example messages and identify relative versus absolute data. This documents the device for future scrub mapping. Leave playback seeking unverified until a mapping exists.
- [ ] **B1 · Observer.** With a module already running compatible firmware, follow the [Observer rehearsal](BYTEBUS_OBSERVER.md). Verify one received end-of-burst per physical burst while disarmed and no new cue. Arm and confirm one quantized launch. Disarm and repeat after any queued launch finishes. Record missing or duplicate events. The on-screen test bypasses the USB path.
- [ ] **V1 · Projector.** Use [desktop projector setup](visual-composition.md#desktop-movies-and-projectors) on a second display. Check aspect ratio, motion and audio alignment with a repeated bright pluck. Open the inspector on the laptop. Confirm the audience sees only the visual output. Close and reopen the projection and check that playback continues.

- [ ] **M2 · MIDI activity.** With [Activity monitor](MIDI_OUTPUT.md#monitor-external-midi) open, play and release a note while clock runs. Confirm that the clock count advances without replacing the note history. Hold the list, move a knob and verify that the data count advances. Release the hold. Check Performance and MK1 LEDs independently during a queued launch. With Observer connected, compare each input with its validated frame count. Check musical output against an external receiver and verify that reconnecting starts a new history.

## Combined rehearsal

- [ ] **R1 · Record and replay.** Capture a performance with a mid-pattern mute, Fill, a continuous A/B movement and a marked pass. Append the wanted range to Song, save a copy, reopen it and replay. Compare the gesture timing, locks and visual transitions against a recording of the live pass. Log external audio or free-running processes separately.
- [ ] **R2 · Stage run.** Run the intended set at show resolution and buffer size without a QWERTY keyboard. Include a dense visual section and a quiet FX return. Record duration, audio dropouts, visual stalls, CPU or audio health warnings, missed cues and any point where a mouse or keyboard became necessary. Verify a reachable way to stop before starting the run.

## Run log

Append one row per build and setup. Include the test ID, expected and actual result, steps to reproduce and an issue or evidence link for failures. Leave unchecked items available for another run.

| Date | Commit and OS | Device, driver and settings | IDs | Pass, fail or blocked | Observations and evidence |
|---|---|---|---|---|---|
| | | | | | |
