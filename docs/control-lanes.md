# Control lanes

The tracker has eight control columns, C1–C8, after its eight audio lanes. They use the same rows, playhead, vertical scrolling and horizontal header alignment as the notes. A control cell can run on an otherwise silent row.

## Bind a column

Scroll horizontally to the control columns and click a header or cell. The control inspector appears above the grid. Choose a named target from the menu:

- **Visual:** zoom, roll, feedback, scene accents, field parameters or the byte pattern. A separate feedback-reset target accepts Reset events.
- **Patch module:** the module's name and persistent number followed by a parameter, or its Trigger / reset action target.
- **Audio lane:** a configured native synth or sampler parameter, or a Trigger / reset action target. The catalog reflects the current instrument and configuration. For example, the S950 clock appears when that converter is configured.
- **Performance, mixer, lane FX, master and optical:** the morph fader, eight voice macros per lane, mixer levels/pans/sends, lane insert parameters, master delay/BEND and the six optical reader parameters.

The inspector shows the parameter's units and saved base. Visual bases come from the selected legacy automation row and current CV rather than a separate set of knobs. Parameters latched by a physical model at an attack are marked **Value takes effect at the next trigger**.

Only one enabled control column may bind the same target. A duplicate binding remains disabled until the other column is disabled or rebound. This prevents two columns from silently competing for one parameter.

## Reusable automation phrases

Play the chain in [Vespers · linked phrases](../examples/automation-phrases.leviathan.json). P00 C1 plays four Cathedral voicings. P01 plays the events in reverse order with a seven-row rotation to keep the attacks on the beat. P02 starts eight rows later in the source. P03 doubles the spacing. Change the first Set in P00 C1 and play the chain again.

### Link and edit

1. Write events in an **Independent rows** column. Its pattern and column are its address, such as P02 C3. You can leave the source pattern outside the song chain or disable its column to keep the phrase silent there.
2. Select another tracker control column and choose **Link phrase**. An unbound column adopts the source target. A bound column offers sources for the same exact parameter on the same destination. Duplicate target rules still apply. The source shows how many columns refer to it.
3. **From** is a hexadecimal row and **Rows** is a decimal count. The initial range is the source pattern's current length. Later length changes leave that range fixed, including any stored rows beyond the playhead. **Chain B** joins another range to the end of A. Sources must be ordinary row columns. No nested links or note locks.
4. The grid displays the transformed events. Edit the source for a shared change. **Make local** replaces the destination's active rows with those events and detaches. **Unlink** restores its underlying rows instead. Both support pattern undo. The floating controls window identifies links and directs editing to the tracker.

### Timing and values

- By default the destination starts at row zero and follows its own pattern rate and swing. Repeat cycles A then B to fill the pattern. Without Repeat, rows after the phrase are empty and normal hold rules apply. Pattern boundaries restart the row mapping.
- Reverse reads the combined row sequence backwards, including rests. Rotate advances the start in that order. These operations move events, including Ramp destinations, without reversing the shape of a rendered curve.
- Stretch spaces events by 1–8 rows and multiplies Ramp durations and LFO periods by the same factor, up to 256 beats. The intervening rows hold. A Trigger fires just once per mapped event.
- Scale multiplies Set and Ramp values and LFO centre and depth. Offset then shifts values and centre in target units. The target still applies its limits. Reduce the transformation if the inspector warns that the result cannot be stored as local cells.
- Changes reach consumers at the next mapped event, including during live playback. Changing a source binding to an incompatible target or mode suspends the link and restores the base. Restore the source or use **Replace A** or **Chain B** to repair it.

Links are optional in the project format. Existing local rows need no migration. Use a build with phrase support for linked projects. The song player reads the current pattern bank directly on events. There is no expanded playback cache.

### Independent phrase clocks

Select a linked column and enable **Transport clock**. Choose 1–16 straight ticks per beat for that link. The default is four. Other columns can stay on swung rows or run at different rates. The header displays the rate. The grid previews successive ticks from beat zero, so the tracker row cursor still describes the notes. The inspector shows the full cycle length in ticks and beats.

Try [Vespers](../examples/automation-phrases.leviathan.json) on P01 alone. Set C1 to three ticks per beat and repeat the pattern. Each eight-beat pass advances 24 ticks through the 32-tick phrase. Listen for the voicing order changing on each pass and lining up again after four passes. With five ticks per beat it advances 40 ticks instead.

- Each link reads the transport beat, including time spent in other patterns. Returning to a link between ticks waits for the next tick. A queued launch never replays a missed trigger. Keep the same link across consecutive patterns for continuous movement.
- Pause freezes phase. Tempo changes preserve phase. Transport reset starts at tick zero. Starting on a selected row uses its scheduled beat without replaying earlier events.
- Repeat wraps after (A rows + B rows) × Stretch ticks. With Repeat off the phrase plays once from the transport origin, even if its column first becomes active later. Ramp and LFO times stay in beats with the normal Stretch multiplier.
- **Make local** requires pattern timing. Disable Transport clock first to deliberately map ticks to rows. **Unlink** restores the original local cells. Use a build with clock support to open projects saved with this option.

## Enter events

Double-click an empty bound cell to enter a Set event at its base value. For an action-only target, double-click enters Trigger, or Reset when Trigger is unavailable. The inspector offers these operations:

| Cell | Behavior |
| --- | --- |
| Empty | Holds the previous row-control value. In note-lock mode, the next accepted note with an empty lock restores the base unless an LFO is active. |
| Set / hold | Sets a parameter in its named units and holds it. |
| Ramp | Moves toward the value over the specified number of quarter-note beats. |
| LFO | Starts a repeating waveform with a period in beats, a centre, a depth and a phase offset. |
| Return to base | Removes that scalar overlay and restores the authored parameter. |
| Trigger | Sends one trigger event to the target instrument. |
| Reset | Sends one reset event to the target instrument, or clears visual feedback. |

Ramp duration and LFO period are independent of the pattern row rate. An eight-beat ramp lasts eight quarter notes whether the pattern runs at ½×, 1× or 2×. [LFO fields and phase](score-controls.md#tempo-modulation-json)

Visual targets have Reset but no generic Trigger operation. Trigger and Reset can appear on a scalar-bound instrument column without changing its parameter binding. Use the separate action target when an independent event column is more convenient.

## Independent rows or note locks

**Independent rows** evaluate each control row without requiring an audio note. Use this for camera movement, changes in the swarm, source-speed ramps, fades and events that occur during rests.

**Note locks · lane N** follows accepted notes from the chosen audio lane. Probability, FILL, nudges and retriggers determine when those controls take effect. A later accepted note with an empty lock returns the parameter to its base unless an LFO is active. A skipped note does not clear an existing lock.

## Edit and undo

Click to select one control cell. Shift-click or Shift+Up/Down extends a row range within that control column. Arrow keys move the control cursor. Escape or **Back to notes** returns to the audio tracker; clicking an audio cell also returns to note editing.

The control toolbar provides Copy controls, Cut controls, Paste controls and Clear controls. Ctrl/Cmd+C, X, V and Delete use the selected controls while the grid owns keyboard input. Text and numeric fields retain normal text-editing shortcuts.

The control clipboard retains its named binding and publishes versioned control data to the system clipboard. It can paste into the same target or an unbound control column, including across app sessions. It will not apply one parameter's values to a different parameter by accident. A pasted duplicate binding is disabled if its source target is already enabled elsewhere. Imported clipboard data is bounded and receives the same parameter validation as saved patterns; unrelated text does not paste stale controls.

Pattern Undo and Redo include bindings, sources, events and values. The generic note-copy and transpose buttons are disabled while a control column is selected; the control-specific buttons remain available below them.

The floating **Controls** window remains available. Both surfaces edit the same
C1–C8 data and use the pattern's existing Undo and Redo history. A gesture in
the floating window is committed before an aligned-grid edit, so undo restores
those actions in order. Visual feedback Reset is available in both editors.

## Free running and composition modes

Each patch module's inspector has **Free running** and **Follow composition** modes. The card header shows FREE or SEQ. Existing projects load modules as Free running.

The Visual clock selector is available in the Scene deck and when a visual control column is selected. Composition mode uses the audio transport's fixed visual clock. Pausing holds its simulation, and restarting establishes a new simulation epoch and clears its feedback history. Free running mode retains the independent visual workflow.

Free simulation continues to advance while the transport is paused; visible motion still depends on the shader's inputs. For example, Aquifer's orbital motion follows musical beat, so a paused beat and unchanged audio input can produce a stationary image even as Free render passes continue.

See [Visual composition clock](visual-composition.md) for timing, queue recovery, live-probe behavior and replay limits.

Changing a saved parameter changes the base; control events are temporary overlays. They do not rewrite that base or rebuild the patch graph on every row.

## Missing targets

Removing a patch module retains its control columns and cells. Their headers and inspector show a missing-target warning. Undoing the removal restores the original module identity and its bindings. Explicitly choosing another target is the other way to repair a binding.

Module numbers are not recycled after deletion, undo, save/reload or starter-patch replacement. A new module cannot silently inherit controls intended for the removed module. Starter patches allocate new module identities and update their own cables; controls for replaced modules remain visibly orphaned.

## Scope

The catalog contains the bounded parameters supported by the current native control registry. Settings that replace samples, rebuild storage, change topology or choose an entire engine remain editor operations. FM register controls use native integer units; the runtime rounds fractional ramp values to the nearest register value.

The existing row automation and eight audio lanes continue to work independently of C1–C8. Projects using controls or composition modes require a version of Leviathan that understands the new project features; older software must not silently discard them.
