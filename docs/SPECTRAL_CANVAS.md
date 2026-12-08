# Spectral canvas (MetaSynth-style) — design

Status: decisions ratified (owner ruling, 2026-12-06); DSP core and the
`Canvas` Séance expander are implemented. The app-side painter and project
persistence are the remaining slice.

## Goal

Let the user paint a time-varying spectral mask over **live audio through
Séance**: a 2D canvas where time is one axis, frequency the other, and
brightness is magnitude. The painting scales (or replaces) the live spectrum
before resynthesis — the MetaSynth "draw the picture, hear the picture" idea,
done as a first-class Séance expander. Drawing a sound from nothing remains the
ANS module's job; the canvas always works on the live spectral frame.

This is clean-room: the phase vocoder is public math, and Séance already
implements it. The canvas is an original editor over the existing frame.

## What already exists

`crates/leviathan-dsp/src/seance.rs` has the core we need:

- `SeanceCore` holds a spectral frame as magnitude + running phase
  (`held_mag: [f32; MAX_BINS]`, `running_phase`, `phase_advance`,
  `prev_live_phase`).
- `ExpanderSpec` / `SeanceSlotConfig` are the in-place frame operations
  (Freeze, Scramble, Cross, Wipe, Bridge) applied between analysis and
  resynthesis.
- `FftSize` gives the bin count (`2049` bins at 4096 FFT).

The canvas is therefore a new expander that writes `held_mag` from an image,
rather than a new spectral engine.

## Model

The canvas is a fixed 2D magnitude image at **painting resolution**, not
FFT-bin resolution:

- **Rows** = log-frequency bands, interpolated to FFT bins on the audio side.
- **Columns** = beats, so a painting loops with the song.
- Each cell is a linear magnitude `0..1`.

Proposed resolution: **48 bands × 64 columns at 4 columns per beat**. That
loops over 16 beats (four bars of 4/4) and costs `48 * 64 * 4 = 12,288` bytes
of magnitude data per canvas. Band edges span 20 Hz – 20 kHz, log-spaced.

The painted image **belongs to the project**: it is owned on the UI side,
saved with the project (round-trip tested), and reaches the audio thread as a
retained snapshot the same way `AudioCommand::SetPatchGraph(Arc<PatchGraph>)`
does. The audio thread never frees or owns it.

There are **two positions**, not one:

- A **capture position** for the live display and "grab current frame". The
  live feed writes here; it scrolls like a spectrogram.
- A **playback position** over the painted image. The live feed never
  overwrites this; the expander reads it in beat time.

## Slices

### 1. DSP core (`leviathan-dsp`, no_std, testable)

- `SpectralCanvas`: a fixed `[[f32; COLUMNS]; MAX_BINS]` (or a caller-owned
  slice, since `MAX_BINS * COLUMNS` is large) with:
  - `advance()` — shift the rolling columns.
  - `write_frame(mag: &[f32])` — copy the current Séance magnitude into the
    newest column.
  - `read_column(col) -> &[f32]` — for the UI to draw.
  - `paint(bin_range, col_range, level, mode)` — set/add/multiply a brush.
  - `apply_to(held_mag: &mut [f32])` — write the current column (or a blend)
    into the resynthesis magnitude.
- Tests: bounds, roll, brush set/add, column round-trip, non-finite safety.

Implemented as `SpectralCanvas` (rolling ring) plus `SpectralCanvasImage`
(the borrowed, beat-tied painted image the expander reads). No allocation in
`no_std`; storage is caller-owned in both.

### 2. Séance integration

- Add a `SeanceSlotConfig::Canvas` expander that scales the live complex frame
  between the existing operations and resynthesis.
- Respect the existing expander order and the `MAX_ROW_EXPANDERS` budget.
- **Multiply is the default.** In multiply mode the painted value is a linear
  gain (1.0 = pass, 0.0 = silence) and the live phase is kept. Replace mode
  uses the live phase as its phase rule; a silent live bin falls back to zero
  phase at the painted magnitude.
- **Magnitude scale.** The canvas stores linear magnitude normalized so 1.0 is
  a full-scale sine at the current FFT size (raw FFT magnitude `n/4`, from the
  Hann window's 0.5 coherent gain). Grab converts raw magnitude in with
  `mag / (n/4)`; replace converts back with `painted * (n/4)`.

### 3. UI editor (app)

- In the Patch Studio, draw the canvas as a spectrogram image; mouse paints
  with a brush (radius, gain, erase), plus a "grab current frame" button and a
  clear.
- Read columns via `read_column`; write via `paint`.
- The live display receives a decimated column per telemetry message, never the
  whole canvas.

## Ratified decisions

1. Purpose: a time-varying mask over live audio through Séance, not a
   from-scratch spectral instrument.
2. Replace/multiply: a toggle, multiply by default.
3. Resolution: log-frequency bands, columns tied to beats.
4. Storage: project-owned on the UI side, retained snapshot to the audio side.
5. Two positions: capture (live display + grab) and playback (painted image).

## Remaining

1. `SeanceSlotConfig::Canvas` through patchbay/control/Patch Studio UI, plus
   host storage of the retained snapshot and passing it into the row step.
2. The spectrogram painter (draw, brush, grab, clear) and telemetry column.
3. Project save/load round-trip for the painted image.
