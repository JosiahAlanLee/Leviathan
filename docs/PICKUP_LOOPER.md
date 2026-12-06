# Pickup looper — ratified design

Status: **Implemented & ratified.** (`LoopBuffer`, `CvFrame::bpm`, `PatchModule::PickupLooper`, caller-owned stereo `loop_storage` in `PatchHostBox`, `control.rs` `0x900..=0x9FF` descriptors, and Patch Studio UI.)

## Goal

A synced, overdub-capable looping lane in the style of a pickup/looper track:
capture a loop of a fixed musical length from a source, keep overdubbing into it
while it plays, and retrigger it as an instrument from the tracker.

## What already exists to reuse

- Capture sources (lane, BEND return, master mix, modular aux) and the
  arm/record/audition/keep flow in `capture.rs` / `capture_review.rs`.
- Sample playback with loop/start/end/sustain (VarSampler, Extended sampler,
  OtisKit) and per-lane input routing (`LaneInput::Lane` / `LaneInput::Capture`).
- The shared `render_mix` path and external echo/kit storage pattern.

This feature is a *live* loop: it records and plays back through the same buffer
continuously, which is the main thing the existing capture flow does not do.

## Patchability (the hard requirement)

The looper must be a first-class patch object, not a lane-only mode. That means
it participates in the patch graph exactly like any other module: a patch can
write into it, read out of it, clear/retrigger it, route audio through it, and
modulate its scalar parameters via `ControlTarget::Patch`.

Concretely:

- Add `PatchModule::PickupLooper` with small inline scalar state (overdub
  feedback, loop length in beats, and trigger/clear flags).
- Register its scalars in `leviathan-dsp/src/control.rs` so the existing
  `ControlTarget::Patch { node, parameter }` path and the snapshot/morph system
  can address them without a second mechanism.
- Own the audio buffer with the caller (the worker), exactly like echo/kit
  storage, and thread it into the patch runtime's per-frame pass; the inline
  `PatchNodeDef` stays small and the graph keeps its fixed node budget.
- Derive loop length from the transport, not from a hardcoded tempo. The patch
  runtime already receives the `CvFrame` each frame, so the node reads
  `beat`/`clock`/`reset` for sync and retrigger. The current per-frame call
  passes a fixed `120.0` BPM; a synced looper needs the real tempo threaded
  through that call.
- Keep the audio buffer out of node-state reconciliation: edits to unrelated
  nodes must not clear a captured loop, but changing the loop length must
  re-anchor it. That split (inline parameter state vs. external audio state) is
  the subtle part that has to be specified and tested explicitly.

This is why the feature was deferred; `LoopBuffer` is the right primitive
because its storage is caller-owned, so it can sit behind the patch node while
the graph itself stays allocation-free and budgeted.

### Patch runtime integration (traced)

Tracing `patch_runtime.rs` / `patchbay.rs` gives the exact shape:

- `PatchModule` is an enum of small inline configs, with exhaustive
  `valid_parameters()`, `input_ports()` and `output_ports()` matches. Add
  `PickupLooper { feedback, beats, source, gain }` and extend those matches.
- Heavy mutable DSP state already lives in owner-keyed pools
  (`seance_owner`/`k2000_pool`/`membrane_pool`/`swarm_pool`...), reconciled by
  `compatible_node_state` (same id + same discriminant + same bypass, with a
  Seance exception). The looper follows the same pattern: its `LoopBuffer`
  heads (24 bytes) go in a `[LoopBuffer; MAX_PATCH_NODES]` array in
  `PatchState`; only the large audio storage is caller-owned.
- `PatchHost::process_frame(&self, cv, bpm: f64, sample_rate, lane_audio,
  kit_audio, sample_bank, extended_sampler)` already takes `bpm`. **Done:**
  `CvFrame` now carries `bpm` (set by the evaluator), and `render_mix` passes
  `cv.bpm` through instead of the previous hardcoded `120.0`.
- Loop length is derived per frame as `beats * 60 / bpm * sample_rate` frames.
  An explicit **Beats** edit re-anchors both heads. Tempo corrections resize the
  window while preserving each head's normalized position, rounded to the nearest
  sample, so MIDI-clock corrections do not restart playback on every tick.
  Unrelated graph edits leave the captured audio untouched because heads and
  storage belong to stable node IDs. The recorded audio is not time-stretched.
- Scalars register in `leviathan-dsp/src/control.rs` with a
  `pickup_looper_field(...)` accessor so `ControlTarget::Patch { node,
  parameter }`, the score control lanes, and the snapshot/morph system all reach
  them through the same path as every other module.

## What is new

1. A live loop buffer with overdub: while playing, new input is mixed into the
   loop with a feedback amount rather than overwriting it.
2. Transport-synced length: the loop captures exactly N beats/bars and wraps on
   the transport, so it stays in time.
3. Pickup semantics on a lane: trigger/retrigger restarts playback at the loop
   head; a rising gate records a pass, a held gate can overdub.
4. (Later) external live input as a source, once live input exists.

## Scope for slice 1

- A `#![no_std]` `LoopBuffer` core in `leviathan-dsp` with external stereo
  storage: `record`, `overdub`, `play`, `advance`, `clear`, and a settable loop
  length in frames. Overdub is `out = old * (1 - feedback) + in * feedback`.
- `PatchModule::PickupLooper` as the primary integration, with the buffer passed
  in per frame and sync/trigger derived from the `CvFrame`.
- Sources for v1: master mix and a lane's post-fader tap. External input is
  deliberately out of scope until live input lands.

## DSP integration

The loop buffer is too large to live inside `SynthRack` (same rule as the morph
bank and echo storage), so the worker owns the stereo storage and passes a
`&mut [[f32; 2]]` slice into the patch runtime's `process_frame`, alongside the
existing echo storage. The real tempo must reach that call instead of the
current fixed `120.0`. The captured loop is then available anywhere in the
graph — recorded from any source, read by any node, and retriggered on the
transport.

## Ratified decisions

1. **Stereo loop** — stereo `[f32; 2]` frames matching master/BEND and all patch audio jacks.
2. **Maximum loop length / storage budget** — `8.0` seconds per slot (`pickup_loop_capacity(sample_rate)`, e.g. 384k frames @ 48 kHz, 768k frames @ 96 kHz), `MAX_PICKUP_SLOTS = 2`, allocated once in `PatchHostBox::new` on the setup thread.
3. **Overdub feedback default** — `0.5` (`out = old * (1 - feedback) + in * feedback`), with `write` synced to `read` on rising `Record` gate for in-phase mid-loop overdubbing.
4. **Source & integration** — first-class `PatchModule::PickupLooper` patch node (`In` audio, `Record` gate, `Trig` gate -> `Loop Out` audio), addressable via `ControlTarget::Patch` (`0x900` feedback, `0x901` beats, `0x902` gain, `0x9FF` output gain, plus `Trigger` retrigger & `Reset` clear) and editable in Patch Studio.

A Trig edge, direct tracker retrigger, or control Trigger also realigns the write
head when Record is already held. Input therefore continues overdubbing the
sample currently playing after a retrigger.

The eight-second storage limit still caps the requested beat window. At tempos
and beat counts exceeding that duration, the actual window is eight seconds.
Tempo changes can shorten or extend the window over the stored audio; this is
phase-preserving looping with sample-position rounding, not time stretching.
See [the DSP integrity corrections](DSP_INTEGRITY_REVIEW_FIXES.md) for regression coverage.
