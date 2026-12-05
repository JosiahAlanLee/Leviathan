# Patch and song editing history

Patch Studio and Song have independent, named undo/redo histories. Each keeps up
to 64 completed actions. They store configuration only: no PCM, project-wide
snapshots, running oscillator state or feedback images. Opening a project starts
new histories. Histories are not serialized into the project.

## Keyboard ownership

| Action | Undo target |
|---|---|
| Click tracker controls, edit a step, enter a note, or open a non-Song deck | Current pattern |
| Click inside Patch Studio, or open it with F8 | Patch |
| Click inside Song, or open it with F7 | Song chain |
| Focus a text field | The text field retains its normal text undo |

Ctrl/Cmd+Z undoes the target's last action. Ctrl/Cmd+Shift+Z or Ctrl+Y redoes it.
An empty history does not fall through to another editor. Open menus and dialogs
retain their input. The detached patch window owns patch undo independently of
the tracker window. Hiding the targeted editor returns keyboard undo to the
pattern.

**Undo pattern**, **Undo patch** and **Undo chain** buttons always act on their
named history. Portrait uses compact Undo/Redo buttons in the tracker toolbar;
their tooltips name the pattern target. Patch and Song show their active keyboard
target. Hovering their
history buttons shows the next action; completed undo/redo also names the action
in that editor's status.

## Patch Studio

History covers module additions/removals, connections/disconnections, starter
patches, Clear Patchbay, activation, bypass, auxiliary level, module parameters,
saved node positions, and shader selection and probe routing inside Patch Studio.
Pan, zoom, Fit and selection remain view operations.

A continuous parameter or node-position drag is one action, including its final
pointer-release value. Returning a drag to its original value creates no action.
A numeric text edit stays one action until that control loses focus, including
multi-digit values that update while typing.
A new edit after undo discards the redo branch. Failed/no-op edits create no
action.

ANS scratch and erase strokes, Clear and plate presets participate in patch
history. Undo restores the complete previous stroke list, including a stroke
displaced when the fixed stroke capacity was full. **Remove last stroke** remains
a direct plate edit and can itself be undone; it is distinct from **Undo patch**.

Hybrid starter presets also restore the shader source they replaced. Sources
are shared configuration snapshots, not GPU images. A graph edit that did not
change the shader or its route leaves later Scene changes to those settings alone.

Configuration restoration uses the existing graph installation and state
compatibility rules. Unchanged compatible modules keep their running state where
that path already permits it. Recreating a removed module cannot restore its old
audio history. Undo does not rewind transport or the GPU feedback field.
Restoring only node positions updates the saved layout without sending a new
DSP graph.

## Song chain

Each entry's menu provides **Move up**, **Move down**, **Insert selected pattern
before**, **Duplicate entry** and **Remove entry**, alongside its mute and
transpose settings. Add appends the selected pattern. Duplicating copies both
the pattern reference and its entry settings; moving keeps them together. An
inserted entry starts with default settings. The existing 64-entry limit applies.

All chain edits and chain undo/redo require paused playback, including completion
of a pending pause request. The UI disables them while running. Each accepted
edit cues the resulting chain at entry 1 while remaining paused; clearing it cues
the selected pattern. This avoids retaining an obsolete sounding-entry index
after a move or deletion. It does not reset the DSP's feedback or effect state.
Pattern selection and Queue Chain remain available during playback.

Chain history contains references and per-entry settings, not pattern contents.
Undoing a MIDI chain append removes its new references but retains the imported
patterns in the pattern bank. Pattern-note undo remains independent.
Open Song to undo the chain references after a MIDI append.

## Regression coverage

The focused tests exercise bounded history and redo branching; exact restoration
of moved/duplicated entries and mute/transpose overrides; rejection of running
chain edits; paused re-cueing; native egui input ordering for independent
tracker/patch/song shortcuts; numeric-text grouping and text-field ownership;
hybrid preset shader restoration; and ANS stroke, Clear and preset restoration.
Pointer-driven patch tests cover layout undo without a DSP
graph installation.

## Native verification

The integrated application suite passed 248 tests with two existing manual
probes ignored and zero compiler warnings. The Linux release application was
then exercised through its native window with Xvfb, Mesa Vulkan and a real CPAL
stream through PulseAudio.

- In Song, duplicating entry 1 changed the two-entry chain to three entries;
  Ctrl+Z restored two, Ctrl+Y restored three, and **Undo chain** restored two.
- In Patch Studio, dragging the KB3 module changed its position. Ctrl+Z restored
  the original position, Ctrl+Y restored the drag, and **Undo patch** restored
  the original again.
- Removing the wired KB3 module removed it and its attached cables. Ctrl+Z
  restored the module and cables, with the completed action named in the panel.
- Saving a separate project copy after these undos preserved the chain,
  patterns, channel settings, lane patches, samples, shader, patch graph and
  node positions exactly. The only serialized difference was the intentionally
  opened Patch Studio view (`off` to `right_split`).

This verifies native Linux interaction and saved configuration restoration.
Physical-device timing and native macOS/Windows interaction were not measured.
