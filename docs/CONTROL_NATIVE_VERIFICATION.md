# Native verification of control lanes

This is the original #153/#154 branch verification record. Its screenshots and
counts describe those commits, not the subsequent main-branch reintegration.
See [the integration review](COMPOSITION_INTEGRATION_REVIEW.md) for the current
compatibility changes and regression results.

Verified on **2026-12-05** using the actual Rust desktop application built from integrated commit `0384f27`, after the PR 149 base update. The subsequent rebase to `3b7e2d0` added only the seven upstream Aquifer tests from PR 148; production source was unchanged.

The isolated release binary had SHA-256 `bc6e318f0f7807d4132a407cafd48a36ac00619c608e84654a409c856274cd89`. It ran under Linux Xorg with Mesa software OpenGL at a 1920×840 application size. Native CPAL output passed through ALSA/PulseAudio at **44.1 kHz, stereo float32**, unity gain, with no sample-rate conversion. Keyboard and mouse input went to the real window; screenshots were captured from X11.

## Tracker, clipboard and persistence

| Check | Observed result |
| --- | --- |
| Eight control columns | C1–C8 appear after all six audio lanes, with named parameter headers and aligned row cells. |
| Ramp editing | C1 Zoom was edited to 0.72 over six quarter-note beats. The same event was copied to rows 04 and 08. |
| Native keyboard clipboard | In a fresh process, Ctrl+C then Ctrl+V copied C1 row 00 to row 08 through the system clipboard. |
| Delete and undo | Delete cleared row 08; Ctrl+Z restored its exact Ramp value and duration. |
| Note-linked source | C7 displays `NOTE 3`; saved source is `Notes(2)`, the zero-based representation of audio lane 3. Its Source speed inspector displays the authored base 0.8200 ratio. |
| Save and reopen | Save As wrote project version 4. Ctrl+O reopened it with Ramp values, bindings, source modes and node modes intact. |
| Isolation of note editing | Exact JSON equality checks passed for every cell in all six audio note lanes and every legacy automation row. All eight control lanes matched the expected edits. |
| Persistent node identity | The saved project retained node IDs 1, 2, 3 and allocation watermark 4. Independent modes remained Free for node 1 and Composition for nodes 2/3. |

The initial native session used Cross modulation (`0x204`) on C6. The public demonstration fixture was subsequently changed to Optic feedback (`0x205`). That known fixture revision was accounted for in the control comparison; the note and legacy-automation comparisons required exact equality.

![Native tracker after saving and reopening the control edits](media/control-lanes-native.png)

## Visual clock through the native renderer

A temporary diagnostic WGSL shader encoded `u.frame_index` into RGB. Shader return stayed **Off**, so the diagnostic did not introduce a GPU-to-audio feedback route. Each comparison covered the 496×280 preview region; the pointer remained outside it.

| Transport and visual mode | Comparison about 1.2 seconds apart |
| --- | --- |
| Paused, Composition, queue 0 | **0 of 138,880 pixels changed.** Sampled RGB remained `(128,0,147)`. |
| Paused, Free running | **138,384 of 138,880 pixels changed.** Sampled RGB advanced from `(39,0,147)` to `(73,0,147)`. |

This checks actual native render advancement independently of whether an artistic shader produces visible motion. Aquifer uses musical beat for its orbital movement; a paused beat and unchanged audio input can give a stationary image even while Free render passes continue.

The diagnostic was then replaced with **Aquifer Swarm 3D**, playback was started and paused, the visual queue drained to zero, and the restored shader was saved. The final project contains `aquifer_swarm_3d.wgsl`, not the diagnostic shader.

![Restored Aquifer scene in Composition mode with the transport paused](media/control-scene-native.png)

## Per-node mode through real audio output

With transport paused, Aquifer node 1 was switched through its native inspector. Dual A/V node 2 and Bessel node 3 remained in Composition throughout. Two-second Pulse monitor captures contained 88,200 stereo float32 frames each:

| Aquifer node 1 mode | RMS | Peak |
| --- | ---: | ---: |
| Free running | 0.0250552 | 0.0951274 |
| Follow composition | 0.0 | 0.0 |

This confirms that the Free node continued producing output independently while the paused Composition nodes stayed silent. Node1 was restored to Free and saved after the check; the exact note/control persistence assertions passed again.

## Limits and reproduction

These are native interaction and behavior checks, not a real-time performance certification. The software-rendered test environment reported two audio underruns during the final session. Composition may also need time to drain already queued visual ticks after pause; comparisons above waited for queue 0. See [Visual composition clock](visual-composition.md) for queue recovery and the distinct limits of live GPU return paths.

To repeat the interaction checks, launch the demonstration project, select C1, enter a Ramp, use the control clipboard, delete and undo, then save and reopen. Compare the saved note and legacy-automation arrays with the starting project. For visual timing, use a shader that reads `frame_index`; an unchanged beat-driven image alone does not establish that rendering has stopped.
