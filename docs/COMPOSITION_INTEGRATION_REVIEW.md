# Control editor and composition clock integration

## Provenance and scope

Main at `a9535d817f18472aebfdc36402b26818b7dacd58` included the named-control
runtime, but not the aligned tracker editor or visual composition clock. The
original PRs had been merged into feature branches:

- [#153](https://github.com/JosiahAlanLee/Leviathan/pull/153): editor commit
  `de1d0c48f2b1ae5bd2526bf8914f2a19d1b0a84b`.
- [#154](https://github.com/JosiahAlanLee/Leviathan/pull/154): clock and regression
  commit `f2f417c0bc9ad1a9aa8e37c462a2413ce941db53`, followed by documentation
  commit `3b7ec2bd55e620d2c207d3d908ff481c5dc0c520`.

This integration restores those commits onto the reviewed main baseline and
adapts them to the later optical, morph, analysis and floating-editor features.
The integration includes the four repair PRs below. All target `main`; this
branch is the complete merge candidate, while the smaller PRs separate the
reviewable repair domains.

| Repair PR | Included branch head | Behavior |
| --- | --- | --- |
| [#172](https://github.com/JosiahAlanLee/Leviathan/pull/172) | `453e87dee33535a7659e7d0ed0b5b55c80ab3501` | [Session validation, Unicode names, control history and visual snapshot units](SESSION_SAFETY_REVIEW_FIXES.md) |
| [#173](https://github.com/JosiahAlanLee/Leviathan/pull/173) | `e5c0276035e8a5bdcd195693c450949a6e92be77` | [Stereo inserts, source routing, looper continuity and stereo analysis](DSP_INTEGRITY_REVIEW_FIXES.md) |
| [#174](https://github.com/JosiahAlanLee/Leviathan/pull/174) | `ae4309653a3dac208011f63fae2cc8644e4f8b23` | [Optical Master capture, effective scanner controls and export guards](OPTICAL_REVIEW_FIXES.md) |
| [#175](https://github.com/JosiahAlanLee/Leviathan/pull/175) | `d331daf1c76bdb484c914850c4445072b71cde06` | [Patch/native morph propagation and prepared runtime lookup](MORPH_RUNTIME_REVIEW_FIXES.md) |

PRs #172 and #173 were merged into `main` while final verification was in
progress, as `659d6a3` and `aa13e1b`. The optical branch then incorporated that
main state without changing its optical implementation. The published integration
commit follows current main and records the repair heads and original composition
feature head as parents. A merge commit preserves that ancestry and lands the
remaining work together. Remaining repair PRs can also be merged individually
before this integration.

## Current behavior

The aligned C1–C8 grid retains its named native/patch targets, row-aligned
scrolling, bound clipboard and visual Reset actions. Its catalog also offers
the current performance, voice macro, mixer, lane FX, master/BEND and optical
targets. New Set cells start from authored bases. Effective live automation is
not copied back into stored bases.
The CLI catalog also lists the visual Reset target, serialized run modes and
the version-4 requirement for visual composition/reset.

The floating Controls editor remains available and edits the same eight lanes.
Both use the existing pattern history. Finishing a floating gesture before a
grid Cut or another pattern edit preserves the ordering of Undo and Redo. Both
surfaces offer visual Reset, including the action-only feedback-reset target.
Numeric typing and dragging in either editor form one undo transaction until
focus/gesture completion. Closing the unrelated floating editor cannot split an
aligned gesture. No-op edits preserve Redo.

Native verification also exposed a project-switch crash: opening a smaller
pattern bank while a higher pattern index was selected left the rest of that UI
frame indexing the new bank with the old selection. The editor refreshes its
selection after file/arrangement actions, and an actual Open-dialog regression
covers replacement during the frame.

Composition uses the original bounded audio-owned 60 Hz stream, pause behavior,
epoch resets, overflow reporting and version-4 persistence. Each tick now also
captures its visual morph entries/fader, analysis uniform block and effective
optical scanner state. Catch-up uses those retained inputs. It does not apply
new UI state retroactively to older frames. The optical guides reflect the
scanner state of the last presented frame.

Restarting while old frames fill the queue cannot invalidate the new epoch.
The producer retains new ticks in startup-allocated bounded storage until the
consumer has retired the old queue, then drains them in order. Ring and retained
ticks share the existing 256-frame budget; a newer restart supersedes the older
pending epoch. Pause still lets the handoff complete without advancing time.

The visual byte parameter follows the same ordering as other fields: fractional
score overlay, then morph, then final integer rounding. A live shader-bus word
is the base for that overlay. This ordering is the same in the hardware and
software paths. Unassigned visual roll is left bit-exact when another field is
morphed.

## Verification

Current regression checks cover the following concrete boundaries:

- Continuous presentation versus a one-second presentation stall, with changing
  morph entries/fader, audio analysis and optical scan settings. Every catch-up
  boundary matches the reference software pixels, retained analysis bytes,
  scan configuration and extracted stereo optical waveform.
- Actual audio-worker command delivery and publication: queued ticks retain the
  old bank and reactive state after new bank, reactive-toggle and optical-reader
  commands; effective scan settings include score and morph values.
- Pause/resume/restart, sample-rate tick boundaries, subframe gate/Reset capture,
  bounded catch-up, visible overflow recovery and saved visual-reset versioning.
  Restart coverage includes a full stale ring, delayed retirement, rapid repeated
  resets, pause during handoff and the unchanged total buffer bound.
- Current target catalog coverage and authored bases; floating gesture followed
  by aligned Cut, Undo and Redo; Reset compatibility in both editor surfaces;
  aligned/floating numeric typing, Enter/blur and one/two-pass layout histories.
- Byte-pattern morph after a zero score overlay and a zero live probe word.
- Existing command/live/WAV exact-output checks, native clipboard payloads and
  egui layout/focus regressions restored with the original feature commits.

The tick producer reads the prepared `CompiledMorph` plan only when a tick is
due. It copies the fixed visual subset rather than copying or rescanning a full
bank on every audio sample. Compiled and reference visual captures have exact
uniform-byte equality, including after the source plan is replaced.

The final CLI catalog addition is also covered by the focused
`catalog_exposes_all_machines_controls_and_sections` regression. All eight
checked-in example projects pass CLI validation; advisory warnings remain visible.

### Final local gates

The final local source revision `48a967140061dcbdaaaa40ea249a43dea1e4f8ec` passed all
required gates on Linux with Rust 1.100.0 and cached dependencies (`--offline`).
The published integration has the same source tree; subsequent changes record
provenance and verification evidence.

| Command | Result |
| --- | --- |
| `cargo check -p leviathan-core --no-default-features` | Passed, zero compiler warnings |
| `cargo check -p leviathan-dsp --no-default-features` | Passed, zero compiler warnings |
| `cargo build --workspace --all-targets` | Passed, zero compiler warnings |
| `cargo test --workspace` | 1,327 passed, 0 failed, 3 ignored; zero compiler warnings |
| `cargo build --release -p leviathan-app` | Passed, zero compiler warnings |

Test totals are app 322, core 58, DSP 896, tuning integration 1 and GPU 50.
The three existing ignored tests are the explicit wall-clock callback probe,
the adapter-dependent wgpu probe and the Otis NaN-frequency regression. The
last remains an existing known edge case outside these repairs; the four
previously ignored insert tests are now active.

The original four repair heads passed their Linux/macOS/Windows mandatory CI
and Android preview workflows before the subsequent main/optical branch sync. The integrated PR carries its own cross-platform check results. These
build/test jobs do not establish physical-device audio or GPU performance.

### Native release verification

The optimized application was exercised through the native UI on Linux with
Xvfb, Mesa lavapipe and a PulseAudio stereo null sink. Final captures below use
the source revision above, after the project-switch crash was fixed.

- Open the original failing file with a snapshot name of 17 accented `é`
  characters (34 UTF-8 bytes), Save As, reopen, and inspect the snapshot name.
  The saved JSON and UI retain the complete name.
- Open the optical reproduction while pattern 2 is selected, then open the
  one-pattern control demo. The replacement draws pattern 1 and remains usable;
  the preceding build crashed in this exact switch. The regression reproduced
  the old panic before the fix and passes with one/two destination patterns and
  one/two layout passes.
- Type `0.750` over `0.650` in aligned C1 row 00. The edit creates one Undo entry;
  Ctrl+Z restores `0.650` and creates one Redo entry.
- Enable the optical reproduction and open Export WAV. The dialog explains
  the unsupported live render and the Master-capture workflow, and disables
  Export before a file can be written.
- Play the Composition demo and observe advancing tracker/audio/visual state.
  With the built-in shader, Pause drains pending frames and holds identical
  viewport pixels across captures 0.7 seconds apart. Reset clears visual history
  and returns the transport to its start.

![Composition demo running in the final native release](media/review-fixes-composition.png)

Additional captures: [typed control edit](media/review-fixes-control-edit.png),
[one-step Undo](media/review-fixes-control-undo.png),
[Unicode save/reopen](media/review-fixes-unicode.png), and
[optical export guard](media/review-fixes-optical-export.png).

The heavier demo shader eventually outran this software GPU and displayed the
bounded timeline's overflow status; Reset recovered it. An earlier virtual-audio
run reported underruns. The final run used a 100 ms PulseAudio latency request
and two software-renderer threads, and logged no audio underrun or Rust panic.
These are functional UI checks in a virtual environment, not a sustained
hardware playback guarantee. The original screenshots in
`CONTROL_NATIVE_VERIFICATION.md` remain historical feature-branch evidence.

## Limits

Live GPU and optical return arrival still affects audio timing. Capturing visual
inputs does not create a deterministic recording of an external feedback loop.
The optical offline-export guard remains in force with its Master-capture
workaround. Live MIDI, shader asset changes and independently running instruments
also remain external inputs.

The CPU fallback preserves captured analysis data but its feedback renderer does
not implement the optional WGSL analysis block. Hardware shaders receive it at
each retained tick. Composition still requires a real audio stream; the UI-only
fallback clock is not a substitute for sample-clock replay.
