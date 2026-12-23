# MIDI output

Leviathan can send its sequenced notes and MIDI clock/transport to one explicitly selected MIDI output port. Output starts **off** on every launch. The port, lane routes, clock setting, timing offset, and armed state belong to the current application session; project files do not store them.

This is live output from the audio transport. Standard MIDI File import/export and incoming MIDI note/CC handling remain separate features. Hardware timing accuracy has not been measured.

## Monitor external MIDI

Open **MIDI → Activity monitor**. The window can stay open while you change workspaces. Opening it leaves the port selections, clock, arming and recording settings alone. The MIDI button flashes green on the left for input and blue on the right for output. Active sensing alone does not light the toolbar.

![MIDI activity window showing simulated jog-wheel CC values and separate LED feedback](media/midi-activity.png)

Select a row to see its device, connection totals and last 16 data messages, newest first. Green means data, blue means timing clock, amber means active sensing and red marks a failed write. The indicators hold for 160 ms. Clock and sensing have separate counters so a steady clock cannot push a controller movement out of the history. A SysEx start is counted once and its payload is omitted. This is a short diagnostic history. It reconstructs status bytes for running status and provides no timing measurements.

| Row | What it tells you |
|---|---|
| Notes / clock | Incoming messages before note audition, recording and clock following |
| Performance | Controller input before pad mappings or action filtering |
| Observer LOW / HIGH | Traffic on each USB input. Check the [Observer panel](BYTEBUS_OBSERVER.md) for frame validity and accepted cues. |
| MIDI out | Successful backend writes including release and panic messages. Check the receiver separately. The last connection remains labelled after disconnection. |
| MK1 LEDs | Writes to the Launchpad LED port, shown as pad coordinates and color codes |

### Identify a jog wheel

1. Use a scratch project. Turn off **MIDI REC** and **Follow MIDI clock**. Keep external output disabled. Select the controller as the ordinary MIDI input. Input can still audition notes and affect mapped controls.
2. Select **Notes / clock** in the monitor. Turn the wheel slowly in one direction and check **Hold history**. This freezes the list while routing, counters and the latest message continue. Take a screenshot or write down the channel, message type, controller number and values.
3. Release the hold and repeat in the other direction, then test faster turns, touch, release and Shift separately. In the simulated example, `B1 16 7F` means channel 2, controller 22, value 127. Repeated small values in one direction and values near 127 in the other suggest relative control. Check the device mode before assigning a meaning to the numbers.

This procedure identifies the messages for a future mapping. It does not assign the wheel to transport.

## Learn performance CC mappings

Select the controller as the ordinary MIDI input, then open **MIDI → Learnable performance CC**. Choose **Morph value**, **Snapshot A**, or **Snapshot B**, press **Learn CC**, and move a knob or fader. The next Control Change is captured instead of performed. Its channel and controller are saved in the project's existing `performance_morph` settings; **Remove** deletes a mapping.

The mapping list displays channels as 01–16 and controllers as 0–127. Project data stores the underlying MIDI wire values: channels 0–15 and controllers 0–127.

Each target and each channel/CC source can have only one mapping. Learning a conflicting target or source replaces the old entry. Snapshot selection divides the absolute 7-bit value across the available snapshots, with 0 selecting the first and 127 the last. These are absolute mappings, not relative/endless-encoder decoding. The fixed performance-controller pads and the older single `midi_cc` morph setting remain independent.

Learned actions use the existing UI-thread performance dispatch and audio commands; they add no real-time callback work or new `AudioCommand` variants. Saving and reloading the project restores the mappings. Invalid channels, controllers, duplicate targets, and duplicate sources are rejected during project validation.

## Connect and enable

1. Start Leviathan with a working audio output and pause its transport. MIDI output cannot be enabled in the silent fallback or while playback is running.
2. Open the transport's **MIDI** menu. In **Output**, use **Refresh outputs** if needed, then select the destination. **Off** disconnects it.
3. Enable **Clock + transport**, assign one or more **Lane 1–8** routes to **Channel 1–16**, or use both. A lane set to **Off** sends no notes. At least one clock or lane route must be selected.
4. If sending **Clock + transport**, turn off incoming **Follow MIDI clock**. Leviathan is the clock master in this mode.
5. Set **Timing offset (ms)** if the receiving hardware needs an adjustment, then select **Enable output** and start playback.

The transport strip shows **MIDI OUT** status. **Panic** is available in the menu and while output is armed. Changing the device or output configuration disarms output and releases its held notes; pause and enable it again after making the change. A successful project load also disarms it.

No new keyboard shortcuts are introduced.

## What is sent

| Output | Behavior |
| --- | --- |
| Timing Clock (`F8`) | 24 pulses per quarter note during playback when clock output is enabled. This does not use the configurable CV clock's PPQN setting. |
| Start (`FA`) | Starts the receiver from the beginning. |
| Continue (`FB`) | Resumes the receiver from its current or explicitly positioned location. |
| Stop (`FC`) | Stops the receiving transport. Leviathan also releases notes it owns. |
| Song Position Pointer (`F2`, two data bytes) | Positions the receiver in sixteenth-note units before a nonzero-position start or seek. Fractional sixteenths are rounded down. |
| Note On / Note Off | The eight sequencer lanes can each use one MIDI channel, including their evaluated note velocity. |

These wire meanings follow the [MIDI Association's MIDI 1.0 message summary](https://midi.org/summary-of-midi-1-0-messages). The UI displays channels **1–16**; the MIDI status nibble and internal route representation use **0–15**.

Authored live CC, program changes, pitch bend, aftertouch, and SysEx output are outside this feature. Panic recovery uses the channel-mode messages described below. Leviathan does not forward incoming MIDI to the output, and it does not create a virtual MIDI port.

### Sequencer note behavior

Output follows the evaluated score, including swing, nudge, probability, FILL conditions, ratchets, gate lengths, and the lane mute/solo audible mask. A rejected or muted step, or a note with zero velocity, does not produce a Note On. A note ends when its gate closes or its lane stops being audible. Unmuting a lane can start a note if its score gate is still high. Replacing a held pitch releases the previous pitch before starting the new one.

The source is the sequencer's lane events. Incoming MIDI audition, tracker preview, and patch/DSP overrides of pitch or gate do not become output notes. A patch can therefore sound different from the external instrument playing the score.

If two lanes hold the same key on the same MIDI channel, Leviathan coalesces them into **one sustained note**. It releases that key only after all owning lanes have released it. A sole owner can retrigger its note; overlapping owners keep the existing note held. This avoids one lane cutting off another, but also means their overlapping attacks and velocities are not independent articulations. Use different channels when the receiver needs to distinguish those lanes.

### Clock ownership and positioning

With **Clock + transport** armed, incoming Timing Clock, Start, Continue, and Stop do not control Leviathan. Enabling incoming **Follow MIDI clock** disarms clock output. Notes-only output can be used without making Leviathan the clock master. No incoming transport message is echoed to the output.

Pause releases output notes and sends Stop while retaining the musical position and clock count; no clocks are sent while paused. An ordinary resume sends Continue without resending Song Position Pointer or repeating the previous clock pulse. A fresh enable or seek at a nonzero position sends Song Position Pointer and Continue. Reset during playback or a new start from the beginning uses Start; resetting while paused keeps the transport stopped. Pattern and song-chain loops keep the clock running without another Start or Song Position Pointer.

Song Position Pointer has sixteenth-note resolution, so a seek inside a sixteenth cannot communicate its finer phase to the receiver.

The Song Position Pointer field is 14 bits: `0..16383` sixteenths, corresponding to encoded quarter-note positions `0..4095.75`. If a fresh synchronization needs a larger value after rounding down, output reports a fault instead of wrapping or silently clamping it. An already running clock can continue past that range; a new seek or synchronization outside the range is unsupported.

## Timing and failure behavior

The audio callback timestamps events against CPAL's predicted playback time plus their sample offset within the callback. A dedicated MIDI sender waits for those deadlines and performs the operating system MIDI calls. Device discovery, opening, sending, closing, and connection destruction stay outside the audio callback; the MIDI event path uses fixed-capacity state and a bounded queue without callback-side allocation or locks.

**Timing offset (ms)** accepts **−100 to +100 ms**. A positive value delays MIDI relative to the predicted audio playback time; a negative value requests an earlier send. An advance is capped to the scheduling lead available at the start of each audio callback, preserving spacing between events within that block. A negative offset cannot make an event arrive before the callback has produced it. The available lead depends on the audio backend and device buffer.

CPAL timestamps and a sender thread do not establish a measured end-to-end timing guarantee. Audio drivers, OS scheduling, MIDI interfaces, USB/DIN transmission, and the receiving instrument all contribute latency and jitter. The offset is an adjustment for a particular setup, not an automatic calibration. Check timing with the intended hardware before relying on it in a performance.

The sender uses bounded events and a transport epoch to reject obsolete work after a reset, disarm, or reconfiguration. An independent audio heartbeat detects a **500 ms** loss of audio progress. A queue overflow or stalled event stream faults and disarms output; it does not replay accumulated clocks or Note Ons as a catch-up burst. The status explains the fault, and recovery requires an explicit enable while paused.

**Panic**, a device/configuration change, and a successful project load invalidate pending output and release held notes. Device errors also disarm output. Ordinary cleanup sends individual Note Off messages for notes Leviathan owns. Panic/fault cleanup additionally sends sustain off (CC64), All Notes Off (CC123), and All Sound Off (CC120) on channels this connection has used; those channel-wide messages can affect other notes sharing the same channels.

Release messages are best effort: a disconnected device cannot receive a Note Off, and a blocking or failed OS MIDI call can delay recovery. The external instrument's own panic control remains useful after an unplug or device failure.

## Verification

The implementation passed all four local Linux gates with **zero compiler warnings**:

```bash
cargo check -p leviathan-core --no-default-features
cargo check -p leviathan-dsp --no-default-features
cargo build --workspace --all-targets
cargo test --workspace
```

The full workspace result was **1,427 passed, 0 failed, 4 existing ignored**. This includes **58 new MIDI regressions**, of which 36 exercise the sender. The tests cover:

- Clock counts, playback timestamps, transport positioning, pause/resume, and continuous pattern-loop clocking.
- Evaluated note lifetimes, probability/FILL/ratchets, mute/solo, pitch replacement, shared keys, and exclusion of audition/preview notes.
- Stale epochs, queue overflow, event-free audio heartbeat loss, device send failures, and best-effort cleanup after a failed release. Newest-generation events survive resets during a slow cleanup and arm publication races; the two cleanup regressions fail against the original implementation.
- Signed offsets, including a negative advance capped once per callback while preserving sample event spacing within the block.
- Delayed backend sends: Start/Continue lead and clock spacing are measured after the send call completes, and overdue events are rejected instead of replayed.
- Session-only defaults, output-enable preconditions, project-load disarm, and incoming-clock/transport ownership races.

The native debug application was also exercised under Xvfb/PulseAudio at its default window size. The MIDI menu remained usable, Enable stayed unavailable without a connected device, Refresh displayed the backend error without a blocking dialog, and the application stayed responsive.

That environment had no `/dev/snd/seq`, so no actual virtual or physical MIDI loop was tested. Debug virtual audio produced underrun diagnostics under software rendering. The native smoke check verifies the UI and backend-error path; it is not a timing, latency, jitter, or stage-performance qualification.
