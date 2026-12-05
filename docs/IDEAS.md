# Idea backlog (unscheduled)

Brainstormed 2026-12-05. Nothing here is committed; it is a parking lot so good
ideas are not lost. See `docs/PERFORMANCE_MORPH.md` for the shipped performance
system these build on.

## Prioritized next

- **Audio → shader analysis.** Feed per-frame spectrum/envelope/onset data to
  the WGSL uniforms so the picture reacts to the music (see
  `docs/AUDIO_SHADER_ANALYSIS.md`).
- **Pickup looper.** A synced, overdub-capable looping lane (Thru-style live
  input + a "pickup machine" trigger), distinct from the current arm/record/keep
  capture.

## Performance / live

- Extend the morph crossfader to custom WGSL uniforms via a declared uniform
  contract, so scenes morph the user's own shader.
- Performance recorder: capture a live pass (morph rides, pattern changes,
  mutes) back onto the timeline as editable automation.
- Quantized scene/pattern launch and break/roll/stutter effects.

## Audio engine

- Convolution reverb with IR loading.
- Transparent timestretch and 64-slice per-step playback.
- Granular voice as a first-class machine.
- Wavetable draw editor for OtisTranswave.

## Visual / A-V

- Audio spectrum/envelope/onset → shader uniforms (the prioritized item above).
- Combined audio+video export in one render.
- Friendlier live shader editing on top of the existing WGSL hot-reload.

## Agentic / backend parity

- Headless command / JSON-RPC surface that drives the same session (set
  pattern, morph, mutes, render) for scripts and agents.
- Render-parity regression harness: live vs. offline WAV byte-diff in CI.

## Workflow

- Visual arrangement view over the chain/song (drag patterns, see structure).
