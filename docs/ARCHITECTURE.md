# Architecture and code map

This guide explains how Leviathan is put together and where to find things in
the source. Read it before your first change. It describes structure that
changes slowly; for rules you must follow, read [AGENTS.md](../AGENTS.md), and
for what each feature does, follow the links to the user guides.

Every path, type and number here was checked against commit `fe282d68`
(16 December 2026). If the code and this page disagree, the code is right;
please fix the page in the same change.

## The system on one page

Leviathan is one native program. A score is evaluated once per audio sample
into a frame of control voltages. That frame drives the synthesizers, and a
copy of it drives the visuals, so sound and picture share one clock.

```mermaid
flowchart LR
  subgraph UI["UI thread (egui)"]
    A[LeviathanApp] --> AC[AudioControl]
    A --> GV[gpu_view and scenes]
  end
  subgraph RT["Audio callback (cpal)"]
    W[RtAudioWorker] --> SP[SongPlayer and TrackerEvaluator]
    SP -- CvFrame --> SR[SynthRack]
    SR <--> PH[PatchHost: Patch Studio graph]
    SR --> OUT[Stereo out]
  end
  AC -- "AudioCommand ring (256)" --> W
  W -- "AudioTelemetry ring (256)" --> A
  W -- "visual and probe streams" --> GV
  A -- "SoundLink UDP, ByteBus LAN" --> NET[Other programs]
  A <-- "Shared memory (rack_link.rs)" --> VCV[Leviathan module in VCV Rack]
```

The same evaluator and rack run without a device for WAV export, probes and
the command line, so an exported file matches what you heard.

## The workspace crates

Dependencies point one way: `core` ← `dsp` ← `app`, and `core` ← `gpu` ← `app`.
`plugins` depends on none of the other runtime crates and is used only by `app`;
`leviathan-vst3-test-gain` is an independent CI fixture.

| Crate | Lines of Rust | Builds without `std` | What it owns |
| --- | ---: | :---: | --- |
| [leviathan-core](../crates/leviathan-core) | 4,900 | Yes | The score model, its timing, and the wire formats. No audio. |
| [leviathan-dsp](../crates/leviathan-dsp) | 97,000 | Yes | Every sound source and effect, the mixer, and the Patch Studio graph. |
| [leviathan-gpu](../crates/leviathan-gpu) | 3,000 plus WGSL | No | Shader sources, uniform layouts, and CPU-side helpers that test without a window. |
| [leviathan-plugins](../crates/leviathan-plugins) | 700 plus VST3 | No | Loading and running third-party CLAP plugins and the documented stereo [VST3 slice](PLUGINS.md#current-vst3-scope), including parameters, state, automation and CV modulation. Audio Units on macOS. |
| [leviathan-vst3-test-gain](../crates/leviathan-vst3-test-gain) | Small fixture | No | Original resource-free stereo VST3 effect with a normalized parameter, state, automation and modulation for cross-platform integration tests. |
| [leviathan-app](../crates/leviathan-app) | 101,000 | No | The window, audio and MIDI devices, project files, export and the command line. |

`leviathan-gpu` does not depend on `wgpu`. The app gets `wgpu` through
`eframe` and does the actual rendering in `gpu_view`.

`leviathan-app` is a library (`src/lib.rs`) with a twelve-line `src/main.rs`.
The library also builds as a `cdylib`, which is how the Android preview loads
it.

## The score model (`leviathan-core`)

Start with `crates/leviathan-core/src/lib.rs`. The types below are the
vocabulary used everywhere else.

| Type | Meaning |
| --- | --- |
| `Pattern` | Up to 64 rows (`ROWS_PER_PATTERN`) on 8 lanes (`NUM_LANES`), plus one automation row per step and a `ControlProgram`. Has its own length, rate and swing. |
| `NoteCell` | One step on one lane: note, velocity, gate length, probability, fill condition, nudge, retrigger count, a `SoundLock` and a `MixerLock`. |
| `SoundLock` | A per-step override of the lane's machine and any of its 8 parameters (`SOUND_PARAMS`). This is the "step lock". |
| `AutomationRow` | The per-row `z`, `roll` and `feedback` values for visuals, and an optional ByteBus word. |
| `control::ControlProgram` | Up to 8 named control lanes (`MAX_CONTROL_LANES`) that automate a `ControlTarget`. See [control lanes](control-lanes.md). |
| `PatternChain` | The song: up to 64 entries (`MAX_CHAIN_ENTRIES`), each with pass counts and `ChainOverrides`. |
| `EngineConfig` | Tempo, sample rate, pitch reference, gate voltage and the probability seed. |
| `TrackerEvaluator` | Turns a `Pattern` into one `CvFrame` per sample. `step_sample` must not allocate. |
| `SongPlayer` | Wraps the evaluator and walks the chain. Its `evaluator` field is public. |
| `CvFrame` | The output of one sample: beat, row, clock and reset voltages, per-lane pitch, gate, velocity and locks, automation values, the 9-channel ByteBus frame, and resolved controls. |
| `SoundLinkPacket` | The 432-byte `#[repr(C)]` packet sent to other programs. Version 3. |

Things worth knowing:

- Probability is deterministic. `passes_probability` hashes the seed, pattern,
  lane, row and bar count with `lowbias32`, so a render repeats exactly.
- Pitch is 1 V per octave and gates are 0 V or `v_high`, the same conventions
  as the Gorgon specification the crate implements.
- Projects from versions 1 to 4 had six lanes (`LEGACY_NUM_LANES`).
  `lane_serde.rs` and `pattern_serde.rs` read the old arrays and fill the two
  added lanes.
- The remaining modules are small and single-purpose: `song.rs` (chain
  playback), `control.rs` (score controls), `phrase.rs` (shared automation
  phrases), `morph.rs` and `morph_compiled.rs` (performance morph snapshots),
  `process.rs` (per-entry process clips), `rack_routing.rs` (lane inputs and
  ByteBus routes), `modulation.rs` (tempo-synced shapes), `sound_link.rs`,
  `bytebus_lan.rs` and `bytebus_usb.rs` (wire formats).

## What happens for each audio sample

The real-time path lives in `RtAudioWorker::next_output` in
`crates/leviathan-app/src/audio.rs`. In order:

1. Apply any MIDI events stamped for this sample.
2. `gestures::step` advances the `SongPlayer` and returns the `CvFrame`,
   whether a note retriggered, and any recorded performance motion.
3. Resolve mutes, the morph position and the active snapshot pair.
4. Hand the frame to the MIDI output sequencer.
5. Merge live MIDI notes or a step preview into the frame.
6. Lend the rack its host-owned storage for this sample in a
   `CaptureSamples` value: sample memory, release tails, the Ion and CZ-5000
   hosts, and the `PatchHost` if a patch graph is active.
7. `SynthRack::render_mix` applies the patch graph's pre-voice overrides,
   renders the eight lane voices, and runs the patch graph on the lane audio.
   Each lane then passes through its insert, high-pass, EQ, compressor and
   drive, then the group buses and returns, then the master bus.
8. Feed the probes, the recorder, the scope and spectrum taps and the audio
   analysis, and publish to the visual stream.
9. On a sample divider, push an `AudioTelemetry` snapshot to the UI.

`SynthRack` is in `crates/leviathan-dsp/src/lib.rs`. Its `render_session_*`
methods are the entry points; the variants differ only in which stems and
morph inputs they take. The struct is asserted to stay under 360 KiB so it can
be initialized on a small stack.

## Threads and what crosses between them

| Thread | Started in | Does |
| --- | --- | --- |
| UI | `run_tracker` in `lib.rs` | Draws egui, owns the project, sends commands, reads telemetry, sends SoundLink UDP. |
| Audio callback | `try_start_audio` in `audio.rs` | Runs `RtAudioWorker`. No allocation, locks or I/O. |
| MIDI output | `midi_output.rs` | Writes to devices. The callback only queues fixed-size packets. |
| Live probes | `live_probes.rs` | Analyses frames from the callback for the probe display. |
| Export | `export.rs`, `heavy.rs`, `mastering/gui.rs` | Offline renders on named worker threads, with progress read by the UI. |
| Launchpad | `midi/launchpad.rs` | Writes LED frames to a Launchpad. |
| Visual sampler, convolution, Droid memory, rework | their own files | One-off background preparation. |

Rules for crossing into the audio callback:

- Everything goes through `AudioControl::send` as an `AudioCommand`. The
  command ring holds 256 entries. If it is full, `AudioControl` keeps the
  command in `pending` and retries in order on `flush`.
- Large data crosses as an `Arc`. `AudioControl` keeps a clone in `retained`
  (see `RetainedSnapshot`) until the callback has let go, so the final drop
  never happens on the audio thread.
- A whole session crosses as one `AudioCommand::ReplaceProject` carrying an
  `AudioProject`, so patterns, samples and transport change on the same
  callback boundary. Each project carries a `generation` number that comes
  back in telemetry; use it to ignore telemetry from the previous session.
- The worker itself is built on the UI thread and handed to the callback
  through a one-slot ring, so device setup never allocates inside the callback.

With no audio device, the app runs an offline `SongPlayer` at 60 Hz
(`OFFLINE_CLOCK_HZ`) so the tracker and visuals still move.

## Project files

A project is one JSON file, `*.leviathan.json`, handled by
`crates/leviathan-app/src/project.rs`.

- `PROJECT_VERSION` is 5. `decode` accepts versions 1 to 5 and `encode` always
  writes 5. A file with a higher version is rejected.
- `Project` holds the tempo, mixer, lane patches, patterns, chain, the four
  sample banks and their regions, an optional custom shader, and
  `InstrumentSettings`.
- `InstrumentSettings` is where almost every newer feature stores its state:
  scenes, the visual graph, clip lanes, routing, the kit, per-instrument
  settings, the Patch Studio graph, performance morph, gestures and the
  mastering spec.
- Sample audio is stored inline as base64 PCM (`pcm.rs`). There are no
  external asset references, which is why a project is one file.
- `validate` rejects out-of-range values with a message. `--validate` and
  `cli_parity::collect_warnings` add non-fatal warnings on top.

[Project authoring](WRITING_PROJECTS.md) describes the format from the
outside. `leviathan-app --catalog` prints the machine, parameter, control and
Patch Studio module tables as JSON, generated from the same code the app runs.

## Offline rendering and the command line

`run_cli_main` in `lib.rs` parses arguments and returns either `LaunchGui` or
an exit code. The usage text is the `CLI_USAGE` constant beside it.

`export::render_observed` is the offline equivalent of the callback. It builds
its own `SongPlayer` and boxed `SynthRack` and calls the same
`render_session_*` methods, so WAV export, stems, probes and movie export share
the real-time DSP. It does not go through `RtAudioWorker`; a feature that lives
only in the worker will be missing from exports.

Three outputs need programs that are not part of the build:

| Output | Needs | Code |
| --- | --- | --- |
| Movie export (`--render-av`) | `ffmpeg` on the path | `gpu_view/movie.rs` |
| Heavy export with `--compile-c` | `hvcc` | `heavy.rs` |
| Heavy parity tests | `g++`, skipped if absent | `heavy.rs` |

## Visuals

| Piece | Where | Role |
| --- | --- | --- |
| Shader sources | `crates/leviathan-gpu/src/*.wgsl`, `lib.rs` | Built-in feedback shaders, the starter template, and the WGSL contract check for custom shaders (`validate_wgsl_contract`). |
| `VisualUniforms`, `AudioUniforms` | `leviathan-gpu/src/lib.rs` | The `#[repr(C)]` blocks every shader receives. |
| `AudioScopeTap` | `leviathan-gpu/src/lib.rs` | Filled on the audio thread; becomes the 256×2 `audio_tex` texture. |
| `render_graph::Plan` | `leviathan-gpu/src/render_graph.rs` | Orders up to 16 visual buses with frame delays. |
| `gpu_view` | `leviathan-app/src/gpu_view.rs` and `gpu_view/graph/` | The `wgpu` renderer and the node types of the visual graph. |
| `scenes` | `leviathan-app/src/scenes.rs` | Scene bank and timeline, evaluated from the song clock. |
| `shader_bus` | `leviathan-app/src/shader_bus.rs` | Picture back into sound: the clocked shader return and 10 CV channels. |
| `visual_timeline` | `leviathan-app/src/visual_timeline.rs` | The 60 Hz stream of audio-owned inputs the visuals consume. |

User guides: [composition clock](visual-composition.md),
[scene shaders](SCENE_SHADERS.md),
[audio-reactive shaders](AUDIO_SHADER_ANALYSIS.md).

## Patch Studio

Patch Studio is a fixed-size modular graph that sits between the lane voices
and the mixer.

| Piece | Where |
| --- | --- |
| Data model and compiler: `PatchGraph`, `PatchModule`, `PatchCable` | `leviathan-dsp/src/patchbay.rs` |
| Execution: `PatchState`, the `PatchHost` trait, `validate_runtime` | `leviathan-dsp/src/patch_runtime.rs` |
| Storage for module state, allocated once at setup | `leviathan-app/src/patch_host.rs` |
| Editor, palette and saved form (`PatchSettings`) | `leviathan-app/src/patch_studio_ui.rs` |

A graph has at most 16 nodes and 48 cables. `PatchModule` has 64 variants.
Heavy modules draw from per-kind slot pools (`MAX_*_SLOTS` at the top of
`patchbay.rs`), and a bypassed node keeps its slot so its state stays tied to
its node ID. Feedback loops are legal: the compiler marks which cable in a
loop carries the one-sample delay, and the runtime uses those marks.

User guide: [graph and modules](MODULAR_PATCH_STUDIO.md).

## Code map: `leviathan-dsp`

`lib.rs` holds `SynthRack`, `MachineKind` (38 lane machines) and the voice
dispatch. `spec.rs` holds `MACHINE_SPECS`, the table of names and parameter
ranges that the UI, the catalog and validation all read.

| Area | Files |
| --- | --- |
| Chip-level cores | `ym2151.rs` (OPM), `ym2414.rs` (OPZ), `es5505.rs` (OTIS), `upd933.rs` (CZ), `opn2_source.rs`, `genesis_*.rs` |
| Lane voices | `fm.rs`, `cz.rs`, `cz_env.rs`, `cz_lane.rs`, `otis.rs`, `otis_twin.rs`, `otis_kit.rs`, `fs77.rs`, `vast.rs`, `vast_k26.rs`, `esq1.rs`, `ion.rs`, `ion_lane.rs`, `gendyn.rs`, `prism.rs`, `sid.rs`, `bass.rs`, `ensemble.rs`, `west.rs`, `voice.rs`, `digital_wave.rs` |
| Percussion | `perc.rs`, `analog_drum.rs`, `fm_perc.rs`, `bessel_membrane.rs`, `beater_impulse.rs` |
| Droid family | `droid.rs`, `droid_graph.rs`, `droid_coupled.rs`, `droid_spectrum.rs`, `droid_imprint.rs`, `droid_memory.rs`, `droid_memory_bank.rs`, `droid_math.rs` |
| Samplers | `sampler.rs`, `jungle_*.rs`, `splice_insert.rs`, `loop_buffer.rs`, `waveset.rs`, `rework.rs`, `captured.rs` |
| K2000 and K2600 | `k2000.rs` and the `k2000_*.rs` files, `k2600_kb3.rs` |
| Patch-only instruments | `murzin_ans.rs`, `aquifer_swarm.rs`, `coda_vowel.rs`, `dual_av_osc.rs`, `disorder_resonator.rs`, `cz5000.rs`, `kinetic.rs`, `helix.rs`, `aggregate.rs` |
| Spectral | `seance.rs`, `seance_scheduler.rs`, `seance_math.rs`, `spectral_canvas.rs`, `pvx.rs` |
| ByteBus | `bbus.rs`, `byte_route.rs`, `bytebus_lab.rs`, `shield.rs`, `sigil.rs`, `watchtower.rs`, `dream.rs`, `oracle.rs` |
| Mixer and effects | `master.rs`, `buses.rs`, `eq.rs`, `drive.rs`, `dynamics.rs`, `lane_dynamics.rs`, `lane_fx.rs`, `echo.rs`, `patch_delay.rs`, `mn3209_chorus.rs`, `bender.rs`, `resonators.rs`, `convolution.rs`, `rhythmic_gain.rs`, `crt_speaker.rs`, `dac.rs` |
| Parameters and control | `control.rs` (stable parameter IDs and how score controls and morph resolve onto them), `lane_knobs.rs`, `macro_units.rs`, `sweep.rs` |
| Shared math | `polyphase.rs`, `oversample.rs`, `esp.rs`, `init.rs` |
| Analysis for visuals | `audio_analysis.rs`, `optical_reader.rs`, `luma_keyer.rs` |

Two conventions recur. Large state is initialized in place through an
`init(slot: &mut MaybeUninit<Self>)` function to keep stack use bounded.
Storage that would need a heap, such as delay lines and sample memory, is
owned by the app and lent to the DSP code; look for "host-owned" in the file
headers.

## Code map: `leviathan-app`

`lib.rs` holds `LeviathanApp`, its `update` loop, the menus and the command
line. Most of the rest is one file per panel or subsystem.

| Area | Files |
| --- | --- |
| Audio engine | `audio.rs`, `audio_health.rs`, `audition.rs`, `capture.rs`, `capture_review.rs`, `kit.rs`, `clip_lanes.rs`, `convolution.rs`, `lane_mix.rs`, `mix_buses.rs` |
| Hosts for DSP storage | `patch_host.rs`, `ion_host.rs`, `droid_memory_host.rs`, and the host types in `splice_ui.rs` and `cz5000_ui.rs` |
| Tracker | `tracker_grid.rs`, `tracker_edit.rs`, `tracker_keys.rs`, `tracker_focus.rs`, `editing_history.rs`, `locks_ui.rs`, `control_ui.rs`, `control_lanes_ui.rs`, `phrase_ui.rs`, `provenance.rs` |
| Workspaces | `workflow_ui.rs` (the `Deck` enum and F1 to F7), `mixer_ui.rs`, `master_ui.rs`, `rack_ui.rs`, `sampler_ui.rs`, `session_ui.rs`, `inspector_ui.rs`, `instrument_browser.rs`, `param_ui.rs`, `ui_style.rs`, `audio_widgets.rs` |
| Instrument editors | `cz_ui.rs`, `cz5000_ui.rs`, `opm_ui.rs`, `esq1_ui.rs`, `ion_ui.rs`, `ion_panel.rs`, `ion_patch_ui.rs`, `jungle_ui.rs`, `perc_ui.rs`, `kit_ui.rs`, `prism_ui.rs`, `drive_ui.rs`, `resonator_ui.rs` |
| Patch Studio | `patch_studio_ui.rs`, `cable_monitor.rs`, `signal_trace.rs`, and the per-module editors `ans_ui.rs`, `swarm_ui.rs`, `coda_vowel_ui.rs`, `disorder_ui.rs`, `dual_av_osc_ui.rs`, `aggregate_ui.rs`, `cartridge_ui.rs`, `luma_keyer_ui.rs`, `transform_ui.rs` |
| Song and performance | `chain_edit.rs`, `song_patterns.rs`, `performance.rs`, `performance_take.rs`, `gestures.rs`, `morph_ui.rs` |
| Visuals | `gpu_view.rs` and `gpu_view/`, `scenes.rs` and `scenes/`, `shader_bus.rs`, `visual_timeline.rs`, `visual_sampler.rs`, `spectrum_tap.rs` |
| Files | `project.rs`, `pcm.rs`, `wav.rs`, `smf.rs`, `eq_file.rs`, `drive_file.rs` |
| Export | `export.rs`, `export_ui.rs`, `heavy.rs` and `heavy/`, `heavy_ui.rs`, `mastering/`, `gen_ui.rs`, `rework_ui.rs` |
| MIDI | `midi.rs` and `midi/`, `midi_output.rs`, `midi_output_sequence.rs`, `midi_output_ui.rs` |
| VCV Rack | `rack_link.rs`, with the module in `rack/` ([layout](../rack/docs/LINK_FORMAT.md)) |
| Network | `link.rs` (SoundLink UDP, port 9477 by default), `bytebus_lan.rs`, `bytebus_studio.rs` |
| Measurement | `probes.rs`, `live_probes.rs`, `probe_ui.rs`, `cli_parity.rs` (catalog, validate, inspect), `audio_seance_probe.rs` |
| Android preview | `android_files.rs`, `android_orientation.rs`, `tablet_ui.rs`, `system_bars.rs` |

## How to make common changes

These lists name the files a change has to touch. They were built by tracing
an existing example through the code, named in each heading.

### Add a lane machine (traced from Prism Harp)

1. Write the voice in a new `leviathan-dsp/src/<name>.rs` and declare it in
   `lib.rs`.
2. Add a variant to `MachineKind` and raise `MACHINE_COUNT`.
3. Add its row to `MACHINE_SPECS` in `spec.rs`.
4. Add its state and dispatch to `VoiceState` in `lib.rs`.
5. In the app, add it to `instrument_browser.rs`, give its parameters labels
   and units in `param_ui.rs` and `param_ui/units.rs`, and handle it in
   `heavy.rs` or mark it unsupported there.
6. Check `project.rs` and `audio.rs` for per-machine settings.
7. Add a case to `leviathan-dsp/examples/voice_demos.rs`.

### Add a Patch Studio module (traced from Gendyn)

1. Add a variant to `PatchModule` in `patchbay.rs`, then fill in each `match`
   the compiler now reports: validity, short tag, display name, input ports
   and output ports.
2. Add its processing arm in `patch_runtime.rs`. If it needs state, add a slot
   pool and a `MAX_*_SLOTS` limit, and allocate the storage in
   `leviathan-app/src/patch_host.rs`.
3. In `patch_studio_ui.rs`, add it to the palette, the saved form, and the
   inspector.
4. Run `leviathan-app --catalog --section patch` and confirm it appears.

### Add something the UI tells the audio thread

1. Add a variant to `AudioCommand` in `audio.rs` and handle it in
   `drain_commands_inner`.
2. If it carries an `Arc`, add a `RetainedSnapshot` variant and retain it in
   `AudioControl::send`.
3. If it is saved with the project, also set it in `AudioProject` so
   `ReplaceProject` restores it, and set it in `export::render_observed` so
   exports match.

### Save a new setting in the project

1. Add the field to `InstrumentSettings` and to the private file structs in
   `project.rs` (`ProjectFile`, `InstrumentFile`) with `#[serde(default)]`, so
   older files still load.
2. Reject bad values in `validate`.
3. Raise `PROJECT_VERSION` only when an older reader would misread the file.
   The last such change was the move from six lanes to eight.

### Make a parameter automatable

Add a `ParameterDescriptor` to `PARAMETERS` in `leviathan-dsp/src/control.rs`
with a new stable ID, then resolve it where the value is consumed with the
`resolve_*` helpers in the same file. IDs are saved in projects, so never
reuse or renumber one. See [named score controls](score-controls.md).

## Tests and the merge gate

Run the four commands in [AGENTS.md](../AGENTS.md#4-mandatory-verification-gate-zero-warnings)
before opening a pull request. CI runs them on Linux, macOS and Windows, and
on Linux also runs the ByteBus LAN and Studio conformance scripts in `tools/`.

| Crate | `#[test]` functions |
| --- | ---: |
| `leviathan-core` | 98 |
| `leviathan-dsp` | 1,446 |
| `leviathan-gpu` | 57 |
| `leviathan-app` | 730 |

Tests sit beside the code in `mod tests`. The wider ones are
`leviathan-app/src/control_audio_tests.rs` (command ring through to WAV),
`probe_tests.rs`, `heavy/parity_tests.rs`, and the DSP integration tests in
`leviathan-dsp/tests/`. The Android preview has its own workflow,
`.github/workflows/android.yml`.

## Around the crates

| Path | Contents |
| --- | --- |
| `examples/` | Demo projects, one per feature. `first-session.leviathan.json` is the starter. |
| `tools/` | Python ByteBus reference implementations and their tests, chip parity checkers, Droid reference generators, and two runtime probes. |
| `tools/inkling-practice/` | The harness from [the practice study](INKLING_PRACTICE.md). |
| `scripts/` | The Android build script, and patch files from tickets T24 to T27 kept for the record. |
| `android/` | The Java activity for the Android preview. |
| `tests/fixtures/` | The SoundLink UDP golden packet. |
| `CLEANROOM.md` | Which outside sources each chip core may draw on. Read it before touching `ym2151.rs`, `ym2414.rs`, `es5505.rs` or `upd933.rs`. |
