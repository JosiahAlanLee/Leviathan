# Optical control, recording and export corrections

The native review found that the optical reader was audible but absent from
Master mix capture, and that Slit X, Slit Spread and Threshold automation reached
the audio oscillator without reaching the visual scanner.

## Recording

**Master mix** now records the stereo optical contribution alongside the rack
output. Monitor audition remains excluded. Lane, BEND and Modular aux taps keep
their existing signal boundaries.

The live output's summation, gain, clipping and left/right channels are unchanged.
The recorder receives the same master sum, before adding monitor audition, and
uses its existing signed 16-bit quantization. Optical audio remains part of the
scope and audio-reactive analysis as before.

## Controls and viewport guides

The audio worker publishes its resolved optical parameters in `AudioTelemetry`.
The next visual scan and the amber slit guides use those effective values,
including score controls and the smoothed performance morph. Saved knob values
remain the authored bases. This applies to Slit X, Slit Spread and Threshold as
well as the existing audio gain, scan frequency and tone controls.

When no audio device is running, the editor resolves the same parameters from
its offline score clock for visual preview. Live GPU readback still arrives
asynchronously; this change does not make a closed optical loop deterministic.
No new keyboard shortcuts or `AudioCommand` variants are introduced.

## Export limit and capture workflow

Offline WAV/stem and Heavy exports now reject a project with the live optical
reader enabled. There is no recorded optical-frame replay in those exporters,
so previously they silently omitted the audible optical instrument. The WAV
dialog explains the limit before submission; CLI `--validate` / `--inspect`
report a warning while the project remains valid for native playback.
`--render-wav` and `--export-heavy` reject the unsupported render before writing
output. Project duration inspection remains available.

For a sample-based offline render:

1. In **Samples (F5) → Capture and Banks**, select **Master mix**, choose a duration
   that fits the displayed capture capacity, arm recording and play.
2. Review the take and choose **Keep capture**. The take preserves both channels.
3. Disable **Scene → Optical Visual → Audio**.
4. Use a **SMPL** lane with **Routing → Capture sample** to sequence the kept take.
   Mute the original lanes when replaying the complete master to avoid doubling
   them, and set the replay lane/effects deliberately: the recorded master
   already includes its original effects.

The existing recorder is bounded to 192,000 frames. This workflow creates a
sequenced sample; it is not unlimited live video/audio capture or a deterministic
reconstruction of the original optical feedback loop.

## Verification

Focused command: `cargo test -p leviathan-app --lib optical`.

All 10 focused tests passed with no compiler warnings. New regressions exercise:

- a real `RtAudioWorker` and `Recorder`, verifying complete stereo Master capture
  sample-for-sample against audible output after quantization, while excluding a
  simultaneously audible monitor take;
- unchanged live output for Master, lane, BEND and Modular aux capture taps;
- score and morph resolution of all three visual scan parameters into telemetry;
- actual software optical extraction and rendered slit-guide separation from
  that telemetry, while preserving saved knob values;
- the export modal's explanation and Enter-key rejection;
- real CLI validation and both export commands, including absence of output;
- WAV/stem and Heavy export guards, with duration inspection preserved.

The final combined workspace build/test and no_std gates are recorded in the PR.
