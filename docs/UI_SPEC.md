# Leviathan UI Specification

**Status** · v0.4, December 15, 2026

**Provenance** · Claude drafted v0.1 from Josiah and Gemini's design session. This revision checks the proposal against the Wave 7 implementation and records the first desktop workflow pass. [Wave 7 baseline](https://github.com/JosiahAlanLee/Leviathan/commit/1641232e44256feed0bbd6bd20cde543163b2aad)

## Desktop workspaces

![Tracker workspace showing the transport, task tabs, pattern controls and step editor](media/desktop-workspaces.png)

The desktop has three rows above the score. The first handles the project, playback and devices. The second selects a workspace and its tools. The third controls the pattern and shows the play position. At smaller widths these rows wrap. The screenshot uses the offline clock, so its audio device is unavailable.

| Workspace | Start here |
|---|---|
| Tracker | Choose **Grid** for maximum width or **Step editor** to change one event. **Step Lock** affects the selected step. |
| Studio | **Lane sound** opens **Lane Patch**, which changes the instrument across the lane. Use **Samples** to load a WAV or record a take. Choose **Routing** for signal paths and ByteBus. |
| Mixer | Adjust channels, sends, effects and buses while the pattern plays. |
| Visuals | Edit the scene, open **Visual patch** to connect generators and effects, or send the picture to a projector. |
| Song | Add patterns to the chain, set repeats and assign visual scenes. Cue the chain before playing it. |
| Performance | [Rehearse a performance](PERFORMANCE.md) with pattern pads, lane mutes and solos, Fill, snapshot morphs, ByteBus and projection. Use [Capture performance](PERFORMANCE.md#turn-a-rehearsal-into-a-song) to record pattern order, A/B morph movements, lane switches and Fill into an editable song. Choose a dedicated controller in **MIDI → Performance input**. |
| Output | Open **Mastering…**, **Export…** for audio and video, or **Export Heavy…** for a game score. You can switch workspaces while the render runs and monitor progress at the top. |

**Patchbay** opens the modular editor in a split or a second window. **Controls** opens pattern automation. Both remain accessible across workspaces. The active workspace follows the editor, including when you switch between Step Lock and Lane Patch or use a function key. Re-selecting the active workspace keeps its current tool. Android retains its existing deck tabs.

### Monitor external MIDI

Open [MIDI → Activity monitor](MIDI_OUTPUT.md#monitor-external-midi) for incoming messages, clock and sensing counters, outgoing notes, transport and Launchpad LED writes. Select a row and use **Hold history** to inspect a controller gesture while the performance continues.

### Trace a signal

Select a lane, then expand **Signal trace** in **Tracker → Step editor**, **Studio → Lane sound** or **Studio → Routing**. The view follows the selected lane and pattern even when another pattern is playing. You can inspect it with transport stopped.

Start with the base input and lane mixer. Check any lane-to-lane VAST feeds, control lanes and shader return. A line such as **Lane 5 notes → C1 → Visual · Zoom** means that notes on lane 5 clock the zoom control. It does not tell you whether the last note fired. The first four lane gates and first two pitches also supply visual base values. A scene or control overlay can change how they appear.

![Lane 5 showing a note-linked zoom control and the six cables in a Séance feedback patch](media/signal-trace.png)

In this example, **Out** carries lane 5 audio into Séance. **Loop** marks paths reachable in both directions through the modules. **In** brings ByteBus and audio back to lane 5. A **delayed feedback** label means the graph reads that cable from the previous frame. The arrow always runs from the source port to its destination.

Select **Highlight lane in Patch Studio**. The traced cables thicken and keep their signal colors. Other patch cables dim. In the screenshot, the extra cable from lane 2 to master aux stays dim. Open **Trace** in the patch toolbar to see the cable list. Select a module card and choose **Module** in that menu to follow the module instead. Choose **Off** to restore normal cable widths.

![Patch Studio with the lane 5 path highlighted and a separate lane 2 cable dimmed](media/patch-trace.png)

Tracing follows configured cables through whole modules and stops at the tracker and mixer endpoints. It includes bypassed modules and disabled patches so you can inspect the wiring before enabling them. A highlighted cable can be silent. Use [parameter provenance](#trace-a-parameter) to check what sets a score value during playback.

### Read live cable activity

Open **Signal trace** or the **Trace** menu in Patch Studio with an audio device running. Cable thickness follows your selection. A **white dot** at a destination jack means the runtime recently read a signal on that cable. An **amber ring** means it saw a ByteBus clock high. With tracing off, all patch cables can show dots. With tracing on, dots follow the highlighted path.

![Séance trace showing audio in both directions and a clock high at the register input](media/cable-activity.png)

This example uses a test tone through the Séance feedback preset. Lane 5 sends and receives audio. The register input saw a clock high. The lookup received a word without a clock high during the same interval.

Read the label next to **In**, **Out** or **Loop** to check what the destination received. Measurements are taken before combining cables. Two opposite signals can both read **Audio** even if their sum is silent. Cables sharing a jack also share the canvas indicator.

| Destination | Reading | How to interpret it |
|---|---|---|
| Audio | Audio / Quiet | Either channel reached 0.0001 in magnitude, about −80 dBFS, or both remained below it. |
| Control voltage | CV / Near zero | The absolute value reached 0.001 V or stayed below it. A constant offset can keep the dot lit. |
| Gate | High / Low | The value reached 1 V or stayed below it. |
| ByteBus | Bus + clock / Bus present / No word | A clock high was observed, a word was available without a clock high, or the source supplied no word. Zero is a valid word. |
| Any cable | No read | The destination did not sample this cable recently. Check bypass, run mode and whether the module uses this input. |

The display holds activity for 150 ms so short pulses remain visible. Several hits can merge into one indication. **Wiring only** appears when the patch is disabled, the graph and readings disagree, or reports have stopped for 350 ms. A lit jack tells you about the input to that destination. To check audible output, follow the return through the mixer and monitor the actual output pair.

### Read macro units

In **Lane Patch** or **Step Lock**, drag the bar to see the musical value. Click the number on the right to enter a normalized value from 0 to 1. The project stores that number. Hover over the bar or number for more detail, especially in a narrow drawer. Step summaries show the lock in the selected engine's units. Parameter provenance uses the lane engine for the base and the step engine for the result.

![FS77 lane patch showing decay time, vowel range, both formant frequencies and algorithm ratio](media/macro-units.png)

Try **FS77 Formant FM**. Set **FormantHz** to 0.42. The two centers are 640 Hz and 1118 Hz, between /o/ and /a/. Lock the same control to 0.50 on one step to hear /a/ at 730 Hz and 1150 Hz with a vowel patch. Clear the lock to inherit the lane again.

| Engines | What the bars show |
|---|---|
| Kick Drum, Sub Bass, Noise Wash, Acid Lead, Chord Stab | Held decay time and drive, level or interval multiplier. Kick Punch shows the pitch sweep above 48 Hz. Acid Drive bypasses shaping at exactly 0.50. |
| FS77 | Held decay, linked formants and algorithm with modulator ratio. Hover over Decay for release. |
| Prism Harp | Pick position along the string, root decay, bridge transfer, register root, damping rate and level. Higher partials and other strings can decay faster. |
| Droid oscillator voices | Oscillator controls, attack and release, pitch bend in semitones, phase in degrees, amplitude and level. |
| Droid graph voices | Shaper and filter names, then the engine's envelope, depth, mix, memory bank or grain direction. Hover over the first four controls for their linked functions. |

Times describe envelope time constants. The bars describe control targets. Modulation, gate state and smoothing can affect the sound. Unmapped controls retain the normalized display.

### Trace a parameter

Open **Tracker → Step editor** or **Studio → Lane sound**, expand **Parameter provenance**, then choose a voice macro (P0–P7) or mixer level, pan, delay send or FX send. The parameter picker follows the same slot when you change lanes. Check the engine name when a step overrides the lane instrument.

- **Selected step** shows the stored value at the cursor. Look for a step lock or kit default that replaces the lane base. An assigned control lane shows its clock and the event written at this row. A blank event can leave earlier automation running. Listed snapshot assignments and control events do not change this stored number.
- **Playback** follows the playing pattern and row on the selected lane. Read down from the lane base through the score control and the A/B blend to the lock. The result appears at the top. A held lock may come from an earlier note. Moving the cursor to another row in the lane leaves playback alone.

![Playback at row 04 showing C1 and the morph contribution while row 00 remains selected](media/parameter-provenance.png)

Here the kick's decay starts at **0.500**. C1 sets it to **0.250**. Morph is at **0%**, fully on A, so snapshot S1 at full depth brings it to **0.600**. B has no assignment. Moving fully to B would restore the control value until another event changes it. The amber lock in the editor belongs to row 00. Playback has reached row 04.

The playback number is a score target reconstructed from the latest frame and current project settings. It can lag edits. The offline clock can show it without an audio device. Gate state, internal instrument modulation, voice latching, MIDI audition, patchbay overrides and mixer smoothing can all affect what you hear. For a listening test, see the [physical checklist](PHYSICAL_TESTING.md).

### Read a tracker step

Select a note or velocity in **Tracker**. The line above the lane headers describes the selected step. Hover another note, velocity or group of marks to inspect it without moving the cursor. The grid keeps hexadecimal velocity values. The summary shows the decimal MIDI value, so `5E` reads as **Velocity 94**.

![Tracker showing six indicators below C-2 in the first lane](media/tracker-indicators.png)

Click or tap the summary to see the full text, named locks and **Indicator key**. In this example the kick lane switches to Prism Harp for one step. During a fill, it has a 75% chance of playing three hits starting four ticks late. The step locks decay and pans 30% left. Outside a fill it stays silent.

![Open summary with decay and pan locks and the key to all six indicators](media/tracker-key.png)

Read the marks from left to right. Only the settings in use appear.

| Mark | Meaning |
|---|---|
| Amber diamond | One or more sound or mixer locks |
| Coral tag | Machine override for this step |
| Partly filled circle | Chance of playing |
| Vertical bars | Number of hits in the step |
| Left or right chevron | Early or late timing |
| Purple line | Play only during a fill. A slash through the line means skip during a fill. |

Turn off **Indicators** for tighter rows. The summary and tooltips remain available. In the note text, `*` signals a lock or override and takes priority over `?` for probability or fill conditions. A rest with stored settings stays silent until enabled.

### Hear a lane and patch it

1. Click a note column, then open **Studio → Lane sound**. The lane number identifies the destination. Click the instrument name and type a name, badge or description. Try `drum`, `wav bank` or `TX81Z`. Selecting a different instrument loads its default macros across the lane. Searching alone leaves it unchanged.
2. Pause and click **Hear C-4** for a short preview without writing a note. This plays the lane sound without the current step's locks. An audio output is required. The screenshot below uses the offline clock.
3. If the pattern sounds different, inspect **Tracker → Step editor → Step Lock**. The engine picker accepts the same searches. Select **Inherit lane** to remove the step's engine override. Parameter locks remain independent.
4. In **Lane sound**, click **Open modular patchbay**. With an empty patchbay, **Start with delay on lane N** connects that lane through a delay and back to its own return. The mix starts at 30% wet. Play a pattern, adjust Mix and compare with bypass. **Undo patch** removes the starter in one edit. Moving the cursor keeps the existing cables in place.

![Lane sound with a VarSampler bank shortcut and a step override](media/studio-lane.png)

### Play a WAV directly

Choose **VarSampler** in **Lane sound**. **Open bank** selects the lane's current bank in **Samples → Capture and Banks**. A WAV dropped here replaces the selected bank for every lane that uses it. To keep the existing sound, select a different bank before dropping. Use **Use B… on lane …** to point the lane at that bank, then **Hear C-4** to check it. The assignment changes only WaveBank. A step can still override the bank.

If the input is a captured take, choose **Routing → Instrument** to play banks. **Waveform** is the separate trim and slice editor for **OtisKit**. Choose **Open kit slots** on an OtisKit lane to inspect its samples.

### Make a variation of a loop

1. Pause playback and click a block header in **Song**. Click **Duplicate**. Song selects the copy, and the two entries still use the same pattern.
2. Check **Shared ×2** above the timeline. A gold bar across another header means edits to the selected pattern also affect that entry. The count is by entry, so a block with four repeats counts once.
3. Click **Make unique**, then **Edit pattern**. Change a note or automation in the tracker. Return to **Song** (F7) and listen to both entries. To change both together, skip **Make unique**.

![Entry 5 shares P06 with entry 3. Each block plays twice.](media/song-variations.png)

**Make unique** uses one free pattern slot. It copies the pattern used by the indicated entry, even if a different pattern is open in the tracker. Automation phrases that read from the original pattern now read from the copy. References to other patterns stay linked. Entry settings and shared resources such as scene slots and instruments keep their existing assignments.

To reuse an existing pattern, open the pattern selector beside the entry number. Each choice shows its duration per pass and the number of entries using it. Switching patterns preserves the entry settings and can change the duration of the song. Both operations act on the first highlighted entry and cue entry 1.

**Undo chain** restores the previous pattern link. The copy stays in the bank along with any edits you made to it. Select it again from the list or use **Redo chain** to restore the assignment. A full bank still allows relinking.

### Arrange and audition a section

Open **Song** (F7) and add a few patterns. Each block is a chain entry. Its width includes pattern length, playback rate and all repeats at the current tempo. The white line shows the current position in the chain. Use **+** to inspect short entries and **Fit** to see the whole piece.

![Song with entries 7 through 9 selected and the Feedback input driving Kinetic Sculpture](media/song-timeline.png)

1. While paused, click a pattern header. **Play from here** starts at that entry and follows the chain. To repeat a passage, Shift-click the other end or change **Through**, then press **Loop**. The gold outline marks the selection. The **Release loop** button names the active range and lets playback continue in place. Selecting a new range alone leaves playback alone.
2. Drag a block onto its new position. **Duplicate** and **Remove** act on the first selected entry. Each copy shares its pattern. Scene assignments, captured gestures, repeats, fills, transpose and mute settings travel with the entry. Click a lane within a block to toggle its entry mute (red). Gold underlines mark scheduled fill passes. **Undo chain** reverses these arrangement edits.
3. Choose an active Patch Studio node under **Process**. In the example, the line shows how the score changes the sculpture's Drive through Feedback. White dots mark control events targeting this node. **Edit controls** opens the selected pattern's shared control lanes. The view includes direct Feedback, Z and Roll inputs. It does not trace indirect connections or predict the simulation's output.
4. Compare scene envelopes spanning the entire entry with recorded morph motion repeating on each pass. Expand **Gestures** for exact captured events, including pair, mute mask and fill state. Dense curves are sampled for display. Lane marks show programmed notes at swung row boundaries, before nudges and conditional playback.

A loop uses the original chain addresses. It changes neither the saved chain nor the export range. A new launch, reset or chain edit clears it. Cueing a section does not reconstruct earlier feedback, external signals or free-running process state.

### Process clips and seeking

A process clip tells a simulation what to do during a Song entry. The same pattern can start a new sculpture, hold the previous pose or let the springs keep moving. The **Inputs** lane shows the score feeding the node. The **Clip** lane shows the instruction and any parameter sweep.

![A Kinetic Sculpture clip sweeping coupling from 12 to 92 percent alongside the Feedback input](media/process-clips.png)

**Try a five-entry arrangement**

1. Open [Kinetic Sculpture](../examples/kinetic-sculpture.leviathan.json), pause, open **Song** and duplicate its single entry four times. Choose **Kinetic Sculpture** under **Process**. Scroll below the timeline for clip controls.
2. Click the first block header, then Shift-click the second. Click **Start**. Entry 1 starts fresh and entry 2 resumes the same simulation. This range edit takes one **Undo chain**. Click entry 1 alone, set **Seed** to 37 and sweep **Coupling** from 12% to 92%.
3. Set entry 3 to **Freeze**, entry 4 to **Resume** and entry 5 to **Stop**. Use **Cue Chain** and play. Watch the mesh stop mid-motion, continue from the same pose and return to rest before the next cycle.

| Clip | Short label | Behavior |
| --- | --- | --- |
| Start | Go | Reset once on entry and start at the seeded blade or plate. Repeats keep evolving. |
| Resume | Run | Use the current process state, including any preceding freeze. |
| Freeze | Hold | Keep geometry, continuous CV and bus words. Silence the process audio and suppress gates and clock pulses. |
| Stop | Off | Clear state on entry and silence the process for the entry. |
| Clear | Blank | Remove the instruction and use the underlying patch, which may run on its own. |

Each entry can address one [Kinetic Sculpture](kinetic-sculpture.md) and one [Double Helix](double-helix.md) by node ID. Clips follow the transport. The global patch stays intact. Assigning a mode over a range copies the first entry's settings across it. Seed and sweep edits affect the first selected entry. A sweep spans all passes of that entry. It replaces the selected base parameter after morph and control overlays. Cabled modulation still applies. Kinetic offers Drive, Damping and Coupling. Helix offers Reach, Rotation and Coupling. The seed selects a starting index from 0 to 255.

**Seek into a process**

Click the time ruler to set the gold mark. **−1** and **+1** jog one tracker row, crossing repeats and entries. The mark stops at the song ends. Pass numbers start at 1 and row numbers at 0. Changing the mark leaves playback alone. Pause and select **Play at mark** to clear the audition loop and jump to the swung row. The score reads the scene, gestures and clip sweep at the destination.

- **Restart** initializes the scored processes from the destination seeds at that row. A frozen destination starts at rest.
- **Carry** keeps the current simulation state even inside a Start clip. Stop always clears. Both choices affect all scored processes at the destination.
- **Hear lead-in** starts audible playback from the selected process's most recent Start, when available. It follows the chain through the marked passage at normal speed. Use this when the motion depends on earlier kicks or feedback.

An immediate jump does not replay skipped events, reconstruct delay tails or recover past external inputs. Lead-in uses the inputs present during playback. For a full performance render, export the chain from its beginning. The jog mark and seek policy are local audition controls. The process clips are saved with the song.

### Walkthrough for a first session

1. Select a lane and follow **Play a WAV directly** above. Check the result with **Hear C-4**.
2. Return to **Tracker**, click a note cell, type a note and press Space. Compare a change in **Step Lock** with a change in **Lane Patch**.
3. In **Visuals**, open **Visual patch**. Use **Controls** to automate a visual parameter. Check the resulting picture in **Performance**.
4. Add three entries in **Song**, assign different scene slots and cue the chain. Check the transitions during playback.
5. Select **Output → Export…**, choose the chain and render a movie. Movie rendering needs FFmpeg and a working GPU backend.

In **Performance**, [mark and select passes](PERFORMANCE.md#keep-part-of-an-improvisation) to turn a section of a live take into Song entries. While paused, the strip shows each repeat separately. Hover for its start time at the current tempo.

## Desktop workflow

Leviathan supports one laptop screen and a desktop arrangement with the tracker on the left and a patching window on a second monitor. The audio callback owns transport while audio is available. The UI and feedback surface consume telemetry without blocking the callback. Leviathan runs independently of Rack.

The tracker remains visible while working in a context deck. The deck and the Voice / Trig subtab stay selected when the cursor moves. The top controls stay in view while either the grid or a deck scrolls.

The lane names and mute/solo controls stay above the vertically scrolling rows.
They share horizontal scrolling with their note/velocity columns. With split
patching open, Voice, Mixer, Routing, and the other context decks use a resizable
drawer below the tracker. A narrow desktop window also uses that drawer. The eight audio lanes and additional control columns can scroll horizontally. Selecting a patch module preserves the divider.

**File** contains Open and Save As; Save and export progress remain in the session
bar. **MIDI** opens device, recording, and clock controls, with an armed REC indicator
on the closed menu. MIDI UI polling continues while the menu is closed. Audio status
is a button: click or tap it for the device/rate or complete error text. SoundLink
configuration lives in its menu, whose label retains active/error status.

Mixer level and sends display percentages (100% level is unity); pan displays L/C/R.
Enter percentages, a directional pan such as `L 25%`, or append `x` for a precise raw
value, such as `0.82462x`. Opening and dismissing a rounded field preserves its exact
stored float. Voice macro labels lead with the parameter name; the tooltip retains
its P0–P7 identifier and normalized 0–1 convention. These are display/entry changes;
the stored values and stereo pan law are unchanged.

| Key | Deck | Controls in this pass |
|---|---|---|
| F1 | Grid | Closes the side pane |
| F2 | Voice / Trig | **Lane Patch** edits the lane's base machine and macros. **Step Lock** shows the effective machine, inherited values and explicit overrides, probability, gate, FILL, nudge and retrigs |
| F3 | Mixer | Eight lane levels, pans and sends, master delay and BEND Space, Echo and ESP |
| F4 | Routing | Input for the selected lane, take trim and looping, transwave frame size and ByteBus clocking, Register and Lookup |
| F5 | Samples | Beat-synced lane or BEND capture, the four VarSampler banks, the eight-slot OtisKit editor and REWORK |
| F6 | Scene | Live feedback, existing WGSL load and hot reload, audio scope and row automation for Z, Roll, Feedback and ByteBus |
| F7 | Song | Edit, cue or queue the existing chain. Shows the active entry, each pattern's duration, and its starting beat in the chain |
| F8 / Shift+F8 | Patch Studio | Cycle hidden/split/detached, or toggle the detached window; available from both native windows |

The telemetry strip shows the edit pattern, transport pattern, row and beat, active chain entry and queued launch, stereo peaks and clipping, the tracker ByteBus word and clock, the held Register/Lookup word when available, the SoundLink controls, capture status and the feedback thumbnail. Clicking the thumbnail opens Scene. Compile jobs, bridge offset and MIDI controller feedback can appear here once the corresponding features exist.

Clicking a tracker cell gives the grid keyboard focus. Tab and arrows continue to
navigate the tracker after that click. Text fields, open menus and dialogs retain
their own keyboard input and normal focus traversal.

| Control | Behavior |
|---|---|
| **Space** | Pause or continue at the transport position. Cursor and pattern selection can be edited during a pause |
| **Play from cursor** / **Shift+Space** | Audition the edit pattern from the cursor's swing-adjusted row. Rows beyond the active length start at its final row. Starts a fresh pass with the current FILL state and clears any queued launch. Chain entries stay saved, and the transport leaves chain mode. The normal evaluator includes any gate active at the target instant, including overlapping nudged notes |
| **Cue Pattern** / **Cue Chain** | Select a playback target while paused. Press Play to start it |
| **Queue Pattern** / **Queue Chain** | Schedule a launch at the next pattern boundary while running |
| **Follow playback** | Off by default. When enabled, shows the playing pattern and keeps the playhead visible. The lane and row of the edit cursor and the open deck stay put. Manual pattern selection turns follow off. Follow yields during cursor input, pointer edits, popups and text entry |
| **-** / **=**, **[** / **]** | Octave and edit step. Deck keys replace the old F1–F4 aliases |
| **Rows** | Navigation, note entry, selection and block edits stay within the active length. Reducing Rows preserves inactive cell data; increase Rows to select and edit it again |

Ctrl/Cmd+C and Ctrl/Cmd+X publish a versioned Leviathan tracker block to the system
clipboard. Ctrl/Cmd+V imports a valid block and ignores unrelated text. The toolbar
Paste button retains the app's internal block clipboard.

The app uses eight lanes, up to 64 rows per pattern, a 64-pattern bank, and a 64-entry chain. Each entry references a pattern. A chain entry's duration is its active rows divided by its rate in rows per beat, multiplied by its [pass count](FLOW_EDITING_HISTORY.md#repeat-counts-and-conditional-fills). Swing preserves that duration. Feedback submits at most one pass per 60 Hz slot and skips missed slots. This caps feedback updates independently of redraw frequency. Display presentation still depends on the window backend.

The default desktop grid fits all eight note columns. The grid and its headers
scroll horizontally together when the window is narrower or when editing control
columns. Portrait uses wider touch cells where space permits and keeps the note
keyboard below the tracker.

**Use note gates** in Voice / Trig (F2) gives each step a distinct attack, even across consecutive 100% gates. The original synth envelopes keep their Decay setting during the gate and move to a short release when it falls. **Lane … one-shot** keeps the full decay on the selected lane and still triggers each step. New projects start with note gates enabled. Projects saved before this control use their original playback until it is enabled. The project stores both choices for live playback and WAV export.

**Export WAV → End fade (0 = off)** accepts 0–60 seconds, with zero as the default.
The fade occupies the final seconds of the existing output, including its tail;
its effective length is capped at the output duration. One envelope scales both
channels of the stereo master, lane stems and shared BEND return. Shader ByteBus
CV retains its data, clock and reset levels. The command-line `--render-wav`
option `--end-fade <seconds>` has the same behavior.

## Wave 8 controls

The [Wave 8 roadmap](../ROADMAP.md#wave-8-t32t35--otiskit-seeded-rework-and-spoonbender-echo--esp) describes the DSP, sample storage and real-time contracts for T32–T35. The Mixer and Samples decks provide the first controls. Use the desktop workflow below to review them on an integrated GPU and audio device.

| Deck | Workflow | Desktop check |
|---|---|---|
| Mixer | Shows `Send → Echo → Space → Return`. Source, ratio and effective time are grouped with the memory cap. Uses **LOOP** inside feedback and **POST** on outgoing repeats, with separate controls for Space and Freeze | Compare `1×` on transport and default ByteBus at 120 BPM (500 ms and 125 ms). Check the clamp, Freeze, BEND capture and exported return |
| Routing | The deck shows the lane patch, the selected step's machine, the lane-wide input and the shared capture and ByteBus controls. Choose a lane source for a VAST patch or step lock. A patch matrix with separate audio and clocked ByteBus sections remains a UI prototype | Trace a take into SMPL, OTIS, OT2 and VAST, plus a lane into VAST on a step lock. Trace the raw tracker word through Register and Lookup to BBUS, OtisKit or the frame clock |
| Samples | The Capture and Banks tab preserves the stereo take workflow. The OtisKit tab captures directly into the selected slot and marks playing slots for the current lane. The eight-row editor shows Tune, Decay, Level, Filter, Start and Reverse. REWORK provides a waveform comparison and monitor audition before committing PCM | Capture to a named target, audition and replace it, and observe armed, recording and processing states. Check that a stale REWORK result leaves the newer sample intact and that save/reopen restores the committed PCM |

The Waveform view has a WAV drop empty state, labeled trim/split markers, a time
ruler, and trim/cursor readouts in seconds with exact frames on hover. Its existing
split-to-kit workflow remains in the central editor; Capture and Banks and OtisKit
remain context views beside or below the tracker. Derive waveforms from peaks cached
per sample generation and keep full-resolution PCM on the host side of the
publication boundary.

Version 2 saves the kit and stereo take as base64 signed 16-bit PCM with frame counts and source rates. The project cap stays at 8 MiB. An automated check saves, reloads and exports a project with a full kit, stereo take, four banks and sixteen patterns. The loader also accepts v1 numeric capture PCM. A 128-pattern × 128-row expansion of the *Trace Current* fixture alone takes about 21 MiB as expanded v1 JSON. Set a storage and migration budget before expanding the grid.

In Voice / Trig (F2), OTIS Twin shows **Scan mode** and **Grit** in both Lane Patch and Step Lock. The controls edit the same stored parameter 7. Changing either control preserves the other, and clearing its step lock restores both inherited values. A stored value of `0.28` shows One shot and 82.35% grit.

When a step plays OtisKit, **Kit velocity gain** edits the stored MIDI velocity in dB and selects the nearest available hit gain. For example, velocity 110 gives −9.75 dB and velocity 94 gives −18.75 dB. The reference is a hit at velocity 127, before slot level and mixer gain. Enter **Silent** for velocity zero. The tracker velocity tooltip uses the effective step machine, including a machine lock.

## Grid and arrangement prototypes

Test the current desktop workflow at 1280×840 and 1024×720 using *Trace Current* and *Water Table*. Run from opening a project through selecting and playing the chain, tweaking a machine lock, arming a take, checking its route and exporting stems. Use the same sequence with OtisKit, REWORK and BEND Echo after Wave 8. Record which tasks lose focus, force scrolling or obscure the current pattern or sample target. Evaluate keyboard focus on Linux, macOS and Windows.

| Proposal | Decision to validate |
|---|---|
| Optional **Cond** and **Fx** columns | [Step indicators](#read-a-tracker-step) now show these settings together. If editable columns are added, keep all eight Note/Velocity pairs visible at laptop width by hiding wider columns. Skip hidden columns in keyboard traversal and define how column-specific copy and paste works. Use a documented priority for stacked tokens, or persist an ordering if last-edited display is wanted |
| Bar gutter and folded rows | Define meter, displayed row grouping and true musical bar boundaries. At `2×`, 16 rows are two quarter-note beats. Preserve measured beat durations across playback, MIDI export and WAV export |
| Additional conditions and seek | Currently `NoteCell` carries probability, FILL, nudge and 1–4 retrigs. Specify pass counting and reset for `A:B` and `1ST`, and event ordering for `NEI` across lanes, nudges, retrigs and seeks, before assigning tokens and keys |
| Pattern-wide automation column | `Bxx` can represent both explicit `B00` and absent override, using the existing field plus flag. Preserve legacy nonzero words even without that flag. Future scene slots and `V0..V3` can live alongside the three legacy visual fields. Keep old shader uniforms valid |
| Unit-aware macros | [First pass](#read-macro-units) covers selected controls across 17 engines. Verify remaining mappings against their DSP, especially controls shared by several engine modes. |
| Expanded Song view and performance mode (F8) | Prototype repeats, scene cues, loop markers and entry-start mute baselines. Define how live overrides are cleared and what seek and export replay. Prototype scene pads and lane mutes in performance mode with note entry disabled |
| Undo | Current undo is per-pattern and covers the grid and row edits. Define coalescing and the undo boundaries for mixer, routing, chain, sample swaps and other project edits before moving to a project-wide history |

Use logical shortcuts for app commands and validate physical key positions for piano entry separately. Check current solo shortcuts against Windows language switching. Verify modifier down/up and window focus behavior before choosing a momentary FILL key. MIDI Learn can follow a saved mapping design and CC / Program Change parsing. Note audition, step recording and MIDI Start / Continue / Stop are available now.

## Scene engine and projector

Keep loading and hot-reloading custom WGSL. Prototype the scene library with a small operator subset selected by inspecting the user's existing scene files. The proposed `.scn` format has optional named parameters and a `clear` flag. `Sxx` should switch to a previously compiled pipeline. By default a scene switch preserves the existing feedback buffers. A scene may explicitly clear them.

```text
clear: false
params:
  amount  0.0..1.0 = 0.35
  spin    -1.0..1.0 = 0.1
  density 1..32 = 8

osc(density, 0.1, 0.8)
  .rotate(spin)
  .modulate(noise(3), amount)
  .blend(src(o0), 0.92)
  .out(o0)
```

Use the project's [clean-room policy](../CLEANROOM.md) for synthesis and video. Treat Hydra and hydrapy as behavioral references. Separate the author of the public operator spec and conformance fixtures from the DSL-to-WGSL implementer. Freeze UV conventions, defaults, compositing and feedback order in the fixtures before writing the compiler.

An optional F9 projector viewport should reuse the output texture where the backend supports it. Measure a single display first, then interactive editing on a 120 Hz laptop while a 60 Hz output is active. Record present modes, missed frames, GPU pass time and audio underruns on the target OS and adapters. In wgpu 24, `AutoNoVsync` can fall back to FIFO, `Mailbox` requires surface support, and native pipeline caching is Vulkan-specific. Four 960×540 `Rgba16Float` ping-pong outputs consume about 31.6 MiB for the eight textures alone. Measure redraw, compile and texture budgets on the integrated GPU, including waveform upload and projector output.

A future bundle can hold score JSON, scene files, WAVs and image assets. Specify it once fixtures cover v1 migration, PCM budgets, relative assets and a complete save/load. Compiled artifacts are disposable and backend-specific.

## Rack bridge parity

Leviathan uses a sample-anchored beat clock and default 4 PPQN CV/ByteBus pulses. Gorgon's 1920 PPQ is score/wire resolution. Its Rack side also evaluates score events, so compatible transport snapshots alone cannot establish equivalent output. For example, the same probability hash `1_936_593_078` for seed `0x1234`, pattern 0, lane 1, row 12 and first pass reduces to 45 in Leviathan and 78 in Rack. A 50% step fires in only one.

Build shared fixtures around gate timing, probability and FILL, swing, nudge, retrigs, seeks and chain repeats, then check ByteBus overlays, parameter projections, multichannel capture and offset behavior. Verify with an existing Rack build using the pinned public contract. Keep loopback SoundLink UDP on port 9477 available through that comparison. [GorgonBridge contract](https://github.com/JosiahAlanLee/Gorgon/blob/22b8d4f0d61e5955deae42f726d57a763b0d8968/spec/bridge-api.md) · [Bus I/O](https://github.com/JosiahAlanLee/Gorgon/blob/22b8d4f0d61e5955deae42f726d57a763b0d8968/spec/bus-io.md)

Treat audio-device recovery as its own transport task. Today the desktop falls back to a UI clock when startup has no device. Test handoff during active playback, a recording, and a change of output sample rate before treating it as hot-swap support.
