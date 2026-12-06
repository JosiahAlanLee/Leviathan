# Your first session in Leviathan

Written against Leviathan 0.1.0, commit `1c7ed6e` (2026-12-06). Allow about
15 minutes once the app is built. The walk-through and screenshots use the
Linux desktop build with a private audio sink.

Keep your terminal in the checkout when you launch the app. The paths below
are relative to that folder. Start with a low output volume. On macOS, use
<kbd>Cmd</kbd> for the file and edit shortcuts shown with <kbd>Ctrl</kbd>.
[Build and launch instructions](INSTALL.md)

## 1. Tour the window

**Goal** Find the transport, the tracker and the context decks.

1. Press <kbd>Ctrl</kbd>+<kbd>O</kbd>. Enter
   `examples/first-session.leviathan.json` and click **Open Project**.
2. Find **Play**, the BPM field and the stereo meter in the top strip. Below
   that, the deck buttons run from **Grid** to **Song**.
3. Press <kbd>F1</kbd> for **Grid**. The eight numbered audio lanes start on the
   left. The control columns start at **C1** to their right. Scroll the grid
   horizontally if you need to reach the later columns.

You should see **Pat 00**, **Rows 16** and a paused transport. The full-window
view below shows where the scene appears when playback is running.

![Full window with the tracker, playback meters, and Scene deck](media/landing/hero.png)

## 2. Play the starter pattern

**Goal** See the link between the playhead and the tracks.

1. With **Grid** open, press <kbd>Space</kbd> to play.
2. Watch the green playhead move down the rows and the stereo meter respond.
3. Press <kbd>Space</kbd> again to pause.

Rows run in hexadecimal from `00` to `0F` in this pattern. The next pass
starts at `00`.

![Eight audio lanes and the first three control columns during playback](media/landing/tracker.png)

## 3. Enter and edit notes

**Goal** Add a note and transpose it by a semitone.

1. In **Grid**, click the note cell in lane **8 FM4**, row `02`.
2. Press <kbd>Q</kbd>. At the displayed **Oct 4** and **Step 1**, this enters
   `C-5` and advances the cursor to the next row.
3. Click the note you just entered. Press <kbd>Ctrl</kbd>+<kbd>↑</kbd> to raise
   it a semitone.

The cell should read `C#5`. The green number beside it is velocity in
hexadecimal. [More tracker keys](KEYBOARD_SHORTCUTS.md)

![The new C-sharp note selected in lane 8, row 02](media/guide/notes.png)

## 4. Choose a lane sound and lock a step

**Goal** Change lane 8's instrument and give one note its own cutoff.

1. Keep lane 8, row `02` selected. Press <kbd>F2</kbd> for **Voice / Trig**.
2. Click **Lane Patch**. Open the **4-Op FM** menu and choose **Acid Lead**.
   Lane 8 now reads **ACID**.
3. Click **Step Lock**. Under **Step Sound Locks**, leave **Engine** on
   **Inherit lane**, check **Cutoff**, and set its number to `0.72`.

The cutoff control should turn amber. The asterisk beside `C#5` marks the step
lock. The other lane 8 notes use the lane patch.

<img src="media/guide/lane-patch.png" width="313" alt="Acid Lead in Lane Patch">
<img src="media/landing/voice-trig.png" width="409" alt="Lane 8 row 02 with Cutoff locked at 0.72">

## 5. Mix the lanes

**Goal** Set lane 8's position and send levels, then adjust master EQ and lane Drive.

1. Press <kbd>F3</kbd> for **Mixer** and press <kbd>Space</kbd>. The strip meters
   are above the faders. The **FX return**, **AUX return** and **Master** meters
   are below the strips.
2. On **L8 ACID**, set the level beneath the fader to `35%`. Set pan above the
   fader to `R 20%`. Set **DLY** to `15%` and **BND** to `10%`. You can click
   each number, type the value and press <kbd>Enter</kbd>.
3. Under the return meters, choose **Master** and keep **Enable EQ** checked.
   Drag one amber point in the graph. The amber line is the EQ curve and the
   blue bars behind it show the spectrum. Scroll the Mixer down if the graph
   is below the fold.
4. On **L8 ACID**, open **Drive**. Leave **Soft / Tape** selected and enter
   `8` for **Drive** and `0.30` for **Mix**. Close the popup and pause playback.

You should see the new values on the strip and a changed EQ curve.
[Meter and spectrum reference](PROBES.md)

<img src="media/landing/mixer.png" width="602" alt="Active lane meters, mixer sends and master EQ">
<img src="media/landing/drive.png" width="342" alt="Soft / Tape Drive on the Acid Lead lane">

## 6. Make a song chain

**Goal** Clone your edited pattern and add it to the arrangement.

1. With playback paused and **Pat 00** selected, press <kbd>F7</kbd> for
   **Song**. The starter has four entries.
2. Click **Clone** in the pattern bar. The pattern selector should change to
   **Pat 02**, a copy of the edited pattern.
3. In **Song chain**, click **Add 02**, then **Cue Chain**. Press <kbd>Space</kbd>
   to play. Press it again to pause before continuing.

The chain should show five entries. The fifth entry should point to pattern
`02`. During playback the triangle marks the playing entry. **Pat 02**
stays selected for editing while **Follow** is off.

![Song chain in playback with the newly added entry for pattern 02](media/landing/song.png)

## 7. Load a sample

**Goal** Make a WAV from the starter and load it into a sampler bank.

1. In a second terminal in the checkout, render one pass of the starter
   pattern into a WAV.

   ```bash
   ./target/release/leviathan-app --render-wav examples/first-session.leviathan.json first-session-sample.wav --tail 0
   ```

   In Windows PowerShell use `.\target\release\leviathan-app.exe` with the
   same arguments. The terminal should report `Rendered WAV`.
2. In the app, press <kbd>F5</kbd> for **Samples**. Open **Waveform**. Type
   `first-session-sample.wav` in **WAV file** and click **Open WAV**.
3. Switch to **Capture and Banks**. Under **VarSampler Banks (WAV Drag & Drop)**,
   select **B0**, enter the same filename and click **Load WAV**. If you need
   more room, collapse **Capture sample**.

You should see the full WAV in **Waveform** and a bank preview in **Capture and
Banks**. The classic bank stores up to 8,192 frames. The status line gives
the imported frame count.

![Rendered starter loop in the waveform editor](media/landing/samples.png)

![The same WAV loaded into VarSampler bank B0](media/guide/sample-bank.png)

## 8. Put a Delay on a lane

**Goal** Patch a tempo-synced delay into lane 2.

1. Press <kbd>F1</kbd> for **Grid**, then <kbd>F8</kbd> to open **Patch Studio**
   beside it.
2. Open **+ Genesis / DAC Stage** and choose **Delay**. Click **Fit patch** so
   you can see **TRACKER OUT**, the Delay card and **MIX & LANE IN**.
3. Under **TRACKER OUT**, click the orange **A** beside **L2**, then click
   **In** on the Delay. Click the Delay's **Out**, then **L2 Audio Ret**.
4. Select the Delay card. In its inspector, leave **Beats** selected, choose
   **1/8T** from the time menu, and set **Mix** to `0.30`.

You should see two orange cables and a time of **172.41 ms** at 116 BPM.
For more room to see the jacks, drag the split divider left. When you finish,
use **Patchbay · Split** → **Tracker Only (F8)** to return to the tracker.
[Patch Studio and Delay reference](MODULAR_PATCH_STUDIO.md#delay)

![Delay wired from lane 2 audio to its return, with its inspector open](media/landing/patch-studio.png)

## 9. Automate the zoom

**Goal** Edit a timed change in a control column.

1. With **Pat 02** selected in **Grid**, click row `04` under **C1**. Its
   target is already **Visual · Zoom**, and the operation is **Ramp**.
2. Change the value to `0.78` and the duration to `1.5` beats. Click each
   number and press <kbd>Enter</kbd> after typing it.
3. Click **Back to notes** to close the control inspector.

Row `04` now shows `/ 0.78 :1.50`. When the playhead reaches it, the zoom
moves toward 0.78 over 1.5 quarter-note beats.
[Control lane operations](control-lanes.md)

![The C1 zoom ramp selected with its value and beat count visible](media/guide/control-ramp.png)

## 10. Watch the Scene deck

**Goal** See the shader follow the edited score.

1. Press <kbd>F6</kbd> for **Scene**. The starter uses **Aquifer Swarm 3D**
   with the **Visual clock** set to **Composition**.
2. Click **Cue** in the pattern strip to cue **Pat 02**, then press
   <kbd>Space</kbd>. Watch **Feedback** and the **Z** readout as the playhead
   passes the C1 ramp.
3. Press <kbd>Space</kbd> to pause.

The field moves and the readout updates during playback. On a fresh open,
the feedback panel can be black until playback starts. After you pause,
**Composition** holds the field once the visual queue drains.
[Visual composition clock](visual-composition.md)

![The Aquifer Swarm 3D field and scope during composition playback](media/landing/scene.png)

## 11. Save, reopen and export

**Goal** Keep a copy of your edits and make a stereo WAV of the chain.

1. Press <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> for **Save As…**. Type
   `first-session-edited.leviathan.json` and click **Save Project**.
2. Press <kbd>Ctrl</kbd>+<kbd>O</kbd>. Enter that same filename and click
   **Open Project**. The filename should appear in the top strip and
   playback should be paused.
3. Click **Export WAV…**. Choose **Song chain**, **16-bit PCM** and **48 kHz**.
   Leave **Loops** at 1 and **Tail** at 0.50 s. Enter `first-session-mix.wav`
   under **WAV file path** and click **Export**.

The top strip should say **Exported first-session-mix.wav**. Your project and
WAV should both be in the checkout folder.

![Save Project with a new project filename](media/guide/save-project.png)

![WAV export set to the song chain with a stereo mix filename](media/landing/wav-export.png)

## 12. Where to go next

**Goal** Find the next editor or reference for your project.

1. Press <kbd>F4</kbd> for **Routing** to find the selected lane's input and
   the ByteBus controls.
2. Pick a workflow to try next.

   - Arrange and perform with [project, chain and mixer controls](REFERENCE.md#projects-pattern-chains--offline-wav-export).
   - Shape a voice with [ESQ-1](ESQ1.md), [OPM FM](FM4_OPM.md) or [Droid instruments](DROID_PORTS.md).
   - Connect a modular graph in [Patch Studio](MODULAR_PATCH_STUDIO.md).
   - Drive parameters with [control lanes](control-lanes.md) or [tempo modulation](score-controls.md).
   - Bring in gear with [MIDI output](MIDI_OUTPUT.md) or [ByteBus LAN](BYTEBUS_LAN.md).

You should see the selected lane's input in **Routing**. The screenshot shows
a ByteBus register holding a word during playback.

![Routing with the lane input, register and held ByteBus word](media/landing/routing.png)
