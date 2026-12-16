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

## Spectrum, trace and spectrogram (`audio_spectra`)

The 256×2 `audio_tex` shows only four band levels. `audio_spectra` adds a real
spectrum, a steadier waveform and their recent history. Any shader may declare
it, and the built-in [Audio passes](visual-composition.md#audio-passes) draw it:

```wgsl
@group(1) @binding(2) var audio_spectra: texture_2d<f32>;   // 512×258 Rgba16Float
```

| Row | R | G | B | A |
| --- | --- | --- | --- | --- |
| 0, spectrum | left | right | mid | mid peak |
| 1, trace | left | right | mid | `head` |
| 2–257, history | left | right | mid | mid peak |

The history is a ring of row 0 from the last 256 visual frames. `head` is a
whole number from 0 to 255. The frame `k` frames ago is in row
`2 + (head + 256 - k) % 256`, so this frame is in row `2 + head`:

```wgsl
let head = u32(textureLoad(audio_spectra, vec2i(0, 1), 0).a + 0.5);
let row = 2u + (head + 256u - k) % 256u;
```

Sample a history row at its centre, `y = (row + 0.5) / 258`, so linear
filtering never blends the newest row with the oldest.

- **Spectrum levels** run from 0 to 1 for −100 to 0 dBFS. Texel x from 0 to 1
  spans 20 Hz to 20 kHz logarithmically: band `b` starts at
  20 Hz × 1000^(b/512).
  - Sample with `x = log2(hz / 20) / log2(1000)`.
  - Use linear filtering, at `y = 0.5 / 66` for row 0.
- **The trace** holds 512 points of the latest 1024 samples, with 1.0 at full
  scale. It starts at a rising zero crossing of mid when there is one, so a
  steady tone holds still.
- **History** gains one row per visual frame, about four seconds at 60 frames
  a second, and starts empty after a reset. Each frame uploads only rows 0 and
  1 and the newest history row, 12 KB.

### How it is measured

The audio worker, and the movie exporter with the same code, feed
`SpectrumTap` with the master pair it also sends to `audio_tex`.
- **Schedule.** Every 512 samples, the tap runs one 4096-point FFT over the
  latest 85 ms (at 48 kHz) with a Hann window. Left is the real input and
  right the imaginary, and the two spectra are separated afterwards. Mid is
  the spectrum of (L + R) / 2.
- **Narrow bands.** Below about 780 Hz at 48 kHz a band is narrower than an FFT bin.
  These bands interpolate the decibels of the four nearest bins
  (Catmull-Rom), so a tone peaks on its own band.
- **Wide bands** take their loudest bin.
- **Smoothing.** Each band rises with a 10 ms time constant and falls with
  250 ms, like a spectrum analyser, so the picture doesn't flicker frame to
  frame. The peak falls at 20 dB a second.
- **Cost.** About 90 µs per analysis on a desktop CPU, under 1% of one core.
  It runs whether or not Audio reactive is on.

Every buffer is allocated when the worker is built. Resets clear the buffers
in place, so the audio callback never allocates. A new Composition epoch
resets the tap with the scope, so renders repeat exactly.

**Verification:**
- **Tap:** a full-scale sine reads within 1.6 dB of 0 dBFS on its own band at
  55 Hz, 440 Hz, 3 kHz and 12 kHz.
  - Two octaves away it is below −60 dB.
  - Left, right and opposite-polarity mid separate.
  - Rise, fall and peak timing hold.
  - White noise has no step where narrow bands meet wide ones.
  - The trace triggers on a rising crossing.
  - Bands above Nyquist stay silent.
- **Texture:** half-float packing and history order are covered by tests in
  `leviathan-gpu`.
- **Contract:** the WGSL contract accepts `@group(1) @binding(2)` as
  `texture_2d<f32>` and still rejects other group 1 bindings.
