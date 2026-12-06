# Audio → shader analysis — ratified design

Status: **Implemented & ratified.**

## Goal

Give the WGSL feedback pipeline a compact, per-frame picture of the *tone* of
the audio so the visual can react to the music, not just to the score. Leviathan
already sends gates and pitches (`VisualUniforms::gate_energy` / `pitch_norm`)
and the `256×2` `audio_tex`; this adds block-rate smoothed level, 3-band
Butterworth energy (250 Hz / 4 kHz), and transient onset.

## What is measured

A small, fixed set computed once per audio block from the master pair:

| Field | Meaning | Range |
| --- | --- | --- |
| `level` | smoothed stereo RMS, `sqrt(mean((L² + R²) / 2))` | `0..1` |
| `low` / `mid` / `high` | three-band Butterworth SVF energy (250 Hz / 4 kHz) | `0..1` |
| `onset` | transient trigger (rising energy above slow envelope) | `0..1` |

## Where it is computed

A `#![no_std]` analyzer in `leviathan-dsp` (`audio_analysis.rs`): independent left/right two-stage
Butterworth (`Q = 0.707`, `damping = sqrt(2)`) state-variable split with
Nyquist-safe Padé `tan`, `seance::sqrt_f32` RMS, fast/slow one-pole followers,
and strict `0..=1` finite clamping (`size_of::<AudioAnalyzer>() <= 128` bytes).
The audio worker runs it on the master output block when `audio_reactive` is
enabled and publishes `AudioAnalysis` in `AudioTelemetry`.

Level and band powers are averaged after separate channel filtering. Equal
opposite-polarity stereo content therefore registers the same energy as matching
channels. A signal in only one channel contributes half the stereo power. Invalid
samples are sanitized per channel; valid audio in the other channel still counts.
This corrects the previous mono-sum cancellation and can increase visual response
for stereo material. It does not change the audio samples sent to the output.

## Delivery to the shader

Keep the existing 64-byte `VisualUniforms` (`@group(0) @binding(0)`), `prev_tex`
(`@group(0) @binding(1)`), and `prev_sampler` (`@group(0) @binding(2)`) frozen.
Add `AudioUniforms` (32-byte `bytemuck` struct: `level`, `low`, `mid`, `high`,
`onset`, `reactive`, `_pad[2]`) as an **optional binding inside `@group(1)`**
alongside `audio_tex`:

```wgsl
@group(0) @binding(0) var<uniform> u: VisualUniforms;   // unchanged (64 B)
@group(0) @binding(1) var prev_tex: texture_2d<f32>;    // unchanged
@group(0) @binding(2) var prev_sampler: sampler;        // unchanged

@group(1) @binding(0) var audio_tex: texture_2d<f32>;   // unchanged (256x2)
@group(1) @binding(1) var<uniform> a: AudioUniforms;    // new, opt-in (32 B)
```

This preserves 100% ABI compatibility with every existing `@group(0)`-only
(`T10`) and `@group(1) @binding(0)` (`T13`) custom `.wgsl` shader. When the
per-project `audio_reactive` toggle is off (default), `AudioUniforms` stays
zeroed (`reactive = 0.0`) and the analyzer is skipped.

## Verification

- `#![no_std]` gate: `cargo check -p leviathan-dsp --no-default-features`
- Analyzer unit tests: silence = zero, 100 Hz / 8 kHz band separation, onset
  spike, deterministic bounded `0..=1` outputs, and low sample-rate / hot /
  non-finite safety.
- ABI: `VisualUniforms` stays 64 bytes; `AudioUniforms` is 32 bytes (16-byte
  aligned); existing custom WGSL shaders still validate untouched.
