# Leviathan

A native, single-binary audio/visual tracker workstation written in Rust (`BSD-3-Clause`).

Leviathan consolidates deterministic Score v3 sequencing, sample-accurate modular CV/ByteBus generation, internal zero-allocation synthesis, GPU ping-pong shader feedback (`wgpu`), and an immediate-mode tracker UI (`egui`) into a single reproducible Cargo workspace—eliminating cross-process interpreter, browser, and legacy OpenGL seams.

## Workspace Architecture

Leviathan uses a strict hexagonal ("ports and adapters") layout so external GPU, audio, or GUI crate updates never touch core timing, score evaluation, or DSP math:

| Crate | `#![no_std]` | External Deps | Responsibility |
| :--- | :--- | :--- | :--- |
| `crates/leviathan-core` | Yes | Optional `serde` only | Score v3 data model (8 note lanes, `FILL` conditions, 64-pattern banks, mixed-rate `PatternChain`, per-step `SoundLock`s, visual automation, undo stack), `lowbias32` probability hashing, `1V/oct` CV & gate evaluation, 9-channel `0V`/`10V` ByteBus encoding, and binary `#[repr(C)]` `SoundLinkPacket` ABI (`432` bytes in native UDP v3). |
| `crates/leviathan-dsp` | Yes | `leviathan-core` only | Zero-allocation 7-machine instrument rack (`KickDrum`, `FourOpFm`, `SubBass`, `NoiseWash`, `VarSampler` 4-bank `UQ16.16` variable-clock sampler, `AcidLead`, `ChordStab`), TPT state-variable filters, click-free per-lane mute/solo gain slew, and stereo `MasterBus` (ping-pong delay, DC blocker, linked soft-knee limiter, peak meters). |
| `crates/leviathan-gpu` | No | `bytemuck` | Uniform buffer layouts (`VisualUniforms`), built-in WGSL ping-pong feedback shader (`FEEDBACK_SHADER_WGSL`), custom `.wgsl` starter template & ABI contract validator, and software reference `FeedbackSurface`. |
| `crates/leviathan-app` | No | `cpal`, `rtrb`, `eframe`, `midir` | Native desktop workstation hosting the lock-free `cpal` real-time audio engine, `rtrb` command/telemetry rings, `.leviathan.json` project persistence, offline WAV & stem exporter, MIDI input, non-blocking `SoundLinkPacket` UDP loopback sender, custom `.wgsl` live hot-reload viewport, and `egui` 64-row tracker editor. |

For the experimental ARM64 tablet build, see the [Android preview build and smoke test](docs/ANDROID_PREVIEW.md).

## Tracker Keyboard Shortcuts

| Action | Shortcut |
| :--- | :--- |
| Pause / resume transport | `Space` |
| Play edited pattern from the cursor row | `Shift+Space` |
| Context deck | `F1` Grid · `F2` Voice / Trig · `F3` Mixer · `F4` Routing · `F5` Samples · `F6` Scene · `F7` Song |
| Save / Save As / Open project | `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+O` (`Cmd` on macOS) |
| Navigate cursor | `Arrows`, `PgUp`/`PgDn` (±16 rows), `Home`/`End`, `Tab` / `Shift+Tab` |
| 2+ octave piano note entry | `Z S X D C V G B H N J M` (lower) & `Q 2 W 3 E R 5 T 6 Y 7 U I 9 0 O P` (upper) |
| Base octave / edit step | `-`/`=` (octave), `[`/`]` (step `0..=16`) |
| Hex velocity (`00`..`7F`) & `AIR` | `0`..`9` / `A`..`F` on `VEL` column; `` ` `` inserts `AIR` trigger |
| Rectangular block selection | `Shift + Arrows`, `Shift + PgUp/PgDn/Home/End`, `Shift + Click`, `Ctrl+A` (active lane → active pattern), `Esc` |
| Undo / Redo (64 steps) | `Ctrl+Z` / `Ctrl+Y` or `Ctrl+Shift+Z` (`Cmd` on macOS) |
| Copy / Cut / Paste block | `Ctrl/Cmd+C` / `Ctrl/Cmd+X` / `Ctrl/Cmd+V` |
| Clear / Wipe locks | `Delete` (clear notes) / `Shift+Delete` (clear notes + `SoundLock`s) |
| Semitone / Octave transpose | `Ctrl + Up/Down` (±1 semitone) / `Ctrl + Shift + Up/Down` (±12 semitones) |
| Per-lane Mute / Solo / Clear all | `Alt + 1..8` (mute), `Alt + Shift + 1..8` (solo), `Alt + 0` (unmute/unsolo all) |

Click a tracker cell to give the grid keyboard focus. `Tab` / `Shift+Tab` cycle through all eight lanes, and arrows navigate the grid. Text fields, open menus and dialogs keep their own keyboard input.

Navigation, note entry, selection and block edits honor **Rows**, the pattern's active length. Reducing **Rows** preserves the inactive cells; increase it again to select and edit those cells.

**Preview edits** auditions explicitly entered notes while paused (on by default). Deletes, velocity changes, paste and running playback do not trigger previews. **Audition step** hears the selected active note without editing it or moving the cursor. See [entry and capture workflow](docs/FLOW_ENTRY_CAPTURE.md).

Copy and Cut write a versioned Leviathan tracker block to the system clipboard. Keyboard Paste accepts valid tracker blocks and ignores unrelated text. The toolbar's **Paste** button continues to use the last block copied within the app.

## Projects, Pattern Chains & Offline WAV Export

- **Save** (`Ctrl/Cmd+S`) stores the pattern bank, chain, tempo, mixer, sound locks, visual automation, custom WGSL shader, and sampler banks with their trim and loop settings in a single `.leviathan.json` file. **Save As** (`Ctrl/Cmd+Shift+S`) chooses a new path, and **Open** (`Ctrl/Cmd+O`) restores the session with playback paused. Saves use project version 5. Versions 1–4 open with their original six lanes and two empty lanes with the current mixer defaults and sweeps off. Saved channel settings take precedence over the defaults.
- **New Pattern** and **Clone** build a bank of up to 64 patterns with independent playback rate multipliers (`1/4x` to `8x`). In **Song** (F7), use **Add** to append the edited pattern to the 64-entry chain. **Cue Chain** selects the chain while paused. **Queue Chain** launches it at the next pattern boundary while playing. **Follow playback** is off by default.
- **Entry settings** transpose notes by −48 to +48 semitones and can skip hits on selected lanes while existing tails ring out. The underlying pattern stays editable as usual. In JSON, a `chain` entry can be an index or an object such as `{"pattern":0,"mute_mask":2,"transpose":12}`. Bits 0–7 mute hits on lanes 1–8. The mask and transpose default to zero. See the [chain example](examples/carbon/chain-overrides.leviathan.json).
- To sweep a lane through a held note, add an `instruments.lane_sweeps` array with eight entries. Use `null` for untouched lanes, or set an object such as `{"bars":4,"cutoff_hz":[180,6000],"level":[0.35,1.0]}`. The triangle moves from the first endpoint to the second at mid-cycle, then returns. A cycle lasts 1–32 four-beat bars of transport time. `cutoff_hz` sets a lane low-pass from 20–20,000 Hz. `level` multiplies the lane fader by 0–2. Omit either control to leave it alone. The array is off by default. See the [sweep example](examples/carbon/held-note-sweep.leviathan.json).
- Set `instruments.release_spillover` to a lane bitmask to let a releasing instrument voice keep sounding under the next hit. For example, `1` enables the second voice on lane 1, and `255` enables it on all eight instrument lanes. It defaults to zero. Captured and externally routed audio use their own playback state. OtisKit has per-slot playback.
- The step inspector's **Mixer locks** set pan and sends on a hit. In JSON add `mix` to a note cell, for example `{"pan":-1,"delay_send":0.5,"fx_send":0.25}`. Use −1 to +1 for pan and 0 to 1 for sends. Omitted controls use the lane mixer. Locks hold until the next hit and also affect a spillover tail on the same lane. See the [two-voice and mixer-lock example](examples/carbon/release-and-mixer-locks.leviathan.json).
- Set `instruments.heavy_calibration` to `true` to use desktop-style KickDrum and SubBass envelopes, source-rate VarSampler gain, and master level in Heavy export. With `instruments.note_gates.enabled` on, those synths sustain their natural decay through the tracker gate and use a 4 ms release time constant after it. This setting defaults to off. See the [level and gate example](examples/carbon/heavy-calibration.leviathan.json).
- **Swing** delays odd rows from 50% to 75% of each two-row pair while preserving pattern length. In **Voice / Trig** (F2), choose **Step Lock**. **Nudge** moves a hit by up to 24 ticks either way (48 ticks per row), and **Retrig** divides the step into up to four evenly spaced hits. Nudges stay within the pattern, with later hits taking over overlapping notes on the same lane.
- Select **PERC**, **WEST**, or **OTIS** in **Lane Patch** to play the electro percussion, West Coast LPG, or transwave scanner voice. Each also supports per-step machine and parameter locks.
- Select **DFLD**, **DFM2**, **DINH**, or **DPFB** for the Rust ports of Droid's Folded phase, two-operator FM, Inharmonic and Phase feedback instruments. They support lane patches, step locks, named macro controls, project saving and native WAV/stem export. Hover a macro for its physical mapping. [Droid port behavior and remaining stages](docs/DROID_PORTS.md).
- Select **ESQ1** for an ESQ-1-inspired hybrid voice with three generated 8-bit wavetable oscillators, filter, four envelopes, three LFOs and stereo pan. Its Voice-deck editor exposes the full shared tracker patch; **ESQ-1 Hybrid Synth** in Patch Studio has its own patch and eight rotating voices. Includes eight presets, named controls/morphs, saved Wheel/Pedal/Pressure sources and native WAV/stem export. [Controls, routing, stereo behavior and limitations](docs/ESQ1.md), [playable example](examples/esq1-demo.leviathan.json).
- Select **OT2** in **Lane Patch** or **Step Lock** for counter-scanning transwaves. **TwinSpread** starts with one reader and blends in detuned unison, a fifth, or an octave as you turn it up. **FilterF2** adds resonance below center and raises the high-pass floor above it.
- Select **FS77** for formant FM. Lock **FormantHz** on individual steps to sequence vowels. Turn up **WaveRcm** to feed an OTIS waveform into the FM, or **SkirtUnv** to widen the formants and add breath. **ResoDac** moves from a resonant low-pass with provisional CZ coloration to a vocal band-pass with YM3012 coloration.
- Select **K26** for three-stage VAST synthesis. **SourceKey** selects detuned saws, hard sync, drawbars, or OTIS wavetables. **PreTilt** filters the source before **TripleAlg** shapes it. **PostReso** adds resonance below center or phaser notches above it.
- **Voice calibration** enables the revised voice gains and detune response for the current project. New sessions start with it on and the calibrated factory patches. Existing sessions open with their original voicing unless calibration was saved on. Selecting a machine or using **Reset** in **Lane Patch** loads the factory patch for the active setting. The calibrated SMPL patch selects bank B1 and a full window. Switching calibration restarts active voices. Calibrated kicks also restart their oscillator on every hit, so each hit has the same attack and polarity.
- Select **BBUS** for the bit-stream FIR and R-2R voice. **Fixed ByteBus word** in the **Scene** deck accepts all 256 values, including `00`. With it off, playback uses the lane hit mask, with lane 1 on bit 0 through lane 8 on bit 7. Auditioning while stopped uses the standalone generator.
- Open **Mixer** (F3) for each lane's level, constant-power pan, and delay and BEND sends. New channels and projects without saved channel settings use centered pan, 76.42% level, and zero sends. **Reset** on a strip restores those settings. The master delay send raises all lanes' delay send together. **M** and **S** in the lane headers control mute and solo. The shared **BEND** panel controls frequency shift, feedback, decay, and Freeze. Freeze holds the current feedback tail while muting new input to the bus.
- **Delay mode** is saved with the project and used by live playback and WAV export. **Slapback** uses the original 17 / 21 ms taps. **Long Ping-Pong** uses fixed 125 / 166.7 ms taps through 96 kHz. Switching modes clears the delay tail.
- In **Samples** (F5) under **VarSampler Banks**, **Start** and **End** mark the active sample region. **Sustain Loop** repeats that region while the lane gate is high and finishes the current pass on release. With sustain looping off, the step's loop and scan locks work within the trim.
- **Extended banks** gives the project 16 additional mono slots, each up to 131,072 frames. These slots play at the source rate on C-4 and use the bank trim and sustain loop. Classic is the default and uses four 8,192-frame banks with the chip clock, scan and loop controls. You can switch between the two sets without losing their samples. For stereo, put the left and right channels in separate extended banks, use identical steps on two VarSampler lanes and pan them left and right. Set **WaveBank** to `(bank + 0.5) / 16` for those steps.
- In JSON, `instruments.extended_sampler` holds `banks` and optionally `regions` in bank order. Omit the object for Classic, or set its `enabled` field to `false` to save the extended slots while playing Classic. A bank stores `name`, `c4_rate_hz`, `original_frames`, `original_sr`, `frame_count` and `pcm_s16le` (signed little-endian 16-bit mono frames in base64). Old `pcm` integer arrays still load. Extended projects have extra room for their PCM payload above the regular 8 MiB file limit. See [Extended VarSampler example](examples/carbon/extended-sampler.leviathan.json).
- **Step playback window** is off by default. Choose **Trim** to use **LpStart** and **LpWindow** as normalized start and end within the bank trim. Both can be locked per step. Choose **4 slices**, **8 slices** or **16 slices** to divide the bank trim evenly. Set **LpStart** to `(slice + 0.5) / slice_count`, numbering slices from zero. Prepare the bank trim to span the loop you want to chop, then sequence hits on the beat. Each window plays once at the pitched sample rate with 2 ms fades at its edges. In JSON set `instruments.sampler_window` to `trim`, `slices4`, `slices8` or `slices16`. See the [slice example](examples/carbon/sampler-slices.leviathan.json).
- In **Voice / Trig** (F2), **Use note gates** gives KICK, FM4, SUB, AIR, ACID and CHRD a short release at gate-off. Consecutive 100% gate steps get separate attacks. Select **Lane … one-shot** for the full decay on that lane. New projects enable note gates. Existing projects open with their saved behavior and can enable the control in F2.
- **Export WAV...** bounces the selected pattern or full chain with the same timing and mixer as live playback. Optional aligned stereo stems include each lane's delay contribution, the shared FX return and the Patch Studio AUX return. These taps precede master EQ, DC blocking and limiting. See [Meters, probes and EQ](docs/PROBES.md) for the stem manifest and the headless and live meter formats. Export starts with an empty tank. With Freeze enabled, the first BEND send starts a 25 ms capture ramp and the tank then holds that sound.
- **End fade (0 = off)** accepts 0–60 seconds and defaults to off. It fades the final seconds of the WAV, including its tail, without extending the file. A fade longer than the output is capped at the output duration. The same envelope scales both stereo channels of the master, lane stems and BEND return; shader ByteBus CV is not faded. Command-line WAV export uses the same setting with `--end-fade`:

```bash
cargo run --release -p leviathan-app -- \
  --render-wav session.leviathan.json master.wav --chain --tail 7 --end-fade 5
```

## Meters, Spectrum and EQ

Open **Mixer** (F3) for stereo peak, true peak, VU and peak hold on every strip and return. Select **Master** or the current lane above the spectrum to edit its EQ. Add a **Probe** from the Patch Studio palette to read a stereo cable in place. See [Meters, probes and EQ](docs/PROBES.md) for command-line examples and the JSON schema.

## Writing projects as an agent

Start from a saved project or an [example](examples). Use `--catalog --section controls`
for parameter IDs and ranges, `--validate` for input diagnostics, and
`--inspect project.leviathan.json --summary` for the saved setup and warnings.

```sh
leviathan-app --validate project.leviathan.json
leviathan-app --render-wav project.leviathan.json mix.wav --chain --probe mix.json
leviathan-app --probe beats.json project.leviathan.json --chain --probe-window beat
```

Compare RMS, peak and spectrum in the same timed windows before and after a
change. Use `lane1` through `lane8` for individual tracks, `fx_return` for echo
and BEND, `aux_return` for Patch Studio AUX, and `master` for the final mix.
[Probe JSON and stems](docs/PROBES.md#headless-json)

- Set `instruments.echo.space_level` to trim the BEND return. The default is 1
  and the range is 0–4. The Master target is `0x825` (2085).
- Use `instruments.lane_sweeps` for transport-locked cutoff and level movement.
  Use an `lfo` cell for a modulation started by a score event, with a fractional
  period in beats and an explicit centre, depth, phase and shape.
  [Project field examples](docs/score-controls.md#tempo-modulation-json)
- ANS `lamp_drive` reaches silence at 0. The node's `params.output_gain`
  defaults to 1. It ranges from 0–2 and uses Patch target `0x3FF` (1023).
  FM Percussion Punch 0 removes the click and pitch chirp. VarSampler and
  SubBass cutoff 0 reaches about 20 Hz.
- Add a wet-only triplet send in Patch Studio with `{"type":"delay","params":{"beats":0.333333333,"tone":0.3}}`.
  Patch control IDs are `0x890` beats, `0x891` ms, `0x892` feedback, `0x893` tone,
  `0x894` low cut in Hz, and `0x895` mix. [Delay example](examples/delay-triplets-demo.leviathan.json)
- Keep the Patch Studio lane return on `auto` for normal use. A lane whose audio
  feeds its own patch path is replaced by the return. Otherwise Auto sums the
  return and tracker audio. `sum` and `replace` select that behavior explicitly.
- Consecutive sampler-window notes can tie when the preceding gate is 1.0.
  To start each slice, leave a gate gap or enable Note Gates to retrigger held
  notes. `--validate` and `--inspect` warn about different windows on such ties.
- Short automation and control arrays are padded on load. `--validate` reports
  each padded array. With `--stems`, give the CLI a folder path.

## Heavy Score Export (UZDoom)

- Click **Export Heavy…** in the top session bar (beside **Export WAV…**) to export the selected pattern or song chain into a clean-room Pure Data 0.57 / Heavy (`hvcc 0.17.3`) score folder ready for UZDoom's `NRHeavyDSP` runtime.
- Every exported folder writes `nr_score.pd`, eight topological lane abstractions (`nr_lane0_<slug>.pd` through `nr_lane7_<slug>.pd`), and `uzdoom_manifest.json` with host loudness trim, BPM, loop geometry, the processing/build contract, and five `@hv_param` game receivers (`nr_section`, `nr_intensity`, `nr_menace`, `nr_room`, `nr_seed`) matching UZDoom's `hv_stringToHash` IDs (`0x98F7B925`, `0x53D4722D`, `0xF0309589`, `0xF1CF7D4C`, `0xBB04757C`). The game mix retains its sub crossover, 22 Hz high-pass and Padé limiter; native calibration uses the 8 Hz DC coefficients and linked knee limiter. Both output stereo `dac~ 1 2` audio.
- Lane/master EQ and Drive, feedback Drive, and floating-point BEND/Echo now have native processing graphs, including Space trim. Regenerated effects can sound different from the old Heavy approximation. [Verified behavior, audible changes and remaining parity work](docs/HEAVY_PARITY.md).
- Enable **Compile C/C++ sources with hvcc (`-g c`)** when `hvcc` is installed on `PATH` (or pointed to by `LEVIATHAN_HVCC`) to emit `heavy/c/Heavy_<namespace>.{h,hpp,cpp}` and `HvHeavy.h`. Build with `-DHV_SIMD_NONE=1 -ffp-contract=off -fno-fast-math` at **48 kHz**; 64-frame processing is tested. Generated factories return null at other rates and compilation rejects unsupported SIMD/fast-math settings. Check the factory result and the manifest's `render_contract`.
- Headless builds can export directly from the command line without opening a window:

```bash
# Export Pure Data + Heavy C/C++ sources for a saved project's song chain
cargo run --release -p leviathan-app -- \
  --export-heavy session.leviathan.json nr_cistern --chain --name cistern --compile-c
```

Copy the exported folder into `src/nr_score_pd/<score_name>/` in UZDoom (adding `"nr_<score_name>:<score_name>"` to `NR_SCORES` in `src/nr_score_pd/CMakeLists.txt` and the `nr_heavy_dsp_entry` row from `uzdoom_manifest.json` to `Scores[]` in `src/nr_heavy_dsp.cpp`), or link `heavy/c/Heavy_nr_<score_name>.cpp` directly into `nr_heavy_dsp`.

## Capture, Sample Processing & ByteBus

- In **Samples** (F5), open **Capture sample** to record a lane after mute, level and pan, the BEND return, the complete **Master mix**, or **Modular aux**. The panel compares the requested duration with the 192,000-frame capacity at the audio device's actual rate and tempo; **Arm capture** is available only when it fits. Recording starts on a transport beat. A later tempo change that makes the take too long stops capture and retains the previous target.
- **Audition capture**, then **Keep capture** to replace the target or **Discard capture** to retain it. **Stereo take** preserves left and right; **OtisKit slot** explicitly averages `(L + R) / 2` to mono. **Copy take as mono** uses the same conversion and leaves the source stereo take intact. See [capture review and source details](docs/FLOW_MODULAR_RESAMPLING.md).
- In **Routing** (F4), set the selected lane to **Capture sample**. **SMPL** plays the take at its original pitch and rate on C4. **Start**, **End**, and **Sustain loop** set the playback region. A sounding note retains its take and region when a new capture becomes available.
- **OTIS** and **OT2** treat the trimmed region as fixed-length frames. Set **samples per frame**, then scan them with **FramePos** or enable **Clock OTIS frames from ByteBus**. **VAST** takes a gated capture sample or a continuous signal from another lane's dry mixer tap. These processors fold stereo input to mono.
- **Register → Lookup → BBUS** clocks the tracker word through a shared register at ByteBus clock edges. Set the reset seed and choose Identity, Invert, Square or Fold. The clocked output can also select OTIS frames independently of BBUS. Captures and routing save with the project and render in WAV and stem exports.

In **Voice / Trig** (F2), **Lane Patch** shows timbre options for the lane's base machine. **Step Lock** shows the options for the machine the selected step plays. Project and lane controls show their scope next to the name.

## BBUS cycle lock

- New sessions restart the **BBUS** register every note cycle (**BBUS cycle lock**, in **Voice / Trig** when the lane plays BBUS). Its sixteen steps are then one period, as when ByteBusLab Parallel Sum's cycle is the pitch, so the voice is pitched and harmonic.
- **Lane grit** lets one lane's register run free across note cycles: the original sound, whose feedback repeats only every 15–255 cycles and reads as a noisy, digital comb around the pitch. Projects saved before the option load with the lock off, so they sound as before.

## Oversampled FM and Acid

- **Oversample FM and Acid** (in **Voice / Trig** on FS77, 4-Op FM and Acid lanes) runs FS77 and the 4-Op FM operators at four times the output rate through a 96-tap decimator and band-limits Acid's saw (polyBLEP), so high notes and deep modulation no longer fold back as low, inharmonic tones. **Lane grit** keeps a lane at the original single rate. New sessions turn it on; projects saved earlier keep the original rendering. Six oversampled FS77 lanes take about a fifth of one core.

## Sample-rate independence

- Voices tuned with per-sample filter coefficients, decays, delays and noise at 48 kHz convert them for the device rate. OTIS and OTIS Twin scale the whole grit update period and carry the fractional remainder to keep its average rate. Settings that update every sample use the host clock.

## OTIS warm tables

- **OTIS warm tables** (in **Voice / Trig** when the lane plays OTIS) adds a darker twin of each transwave table. **TableSel** then alternates bright and warm: the lower half of each quarter plays the original table, the upper half its twin (formant swept lower, partials rolled off above the fourth harmonic, peak-matched). New sessions turn it on; projects saved earlier keep the four bright tables.

## Wave 8 Echo, OtisKit and REWORK

- In **Mixer** (F3), set **Echo mix** to send through Echo before Space. Set **Space mix** to zero for Echo alone. **Transport** follows quarter-notes and **ByteBus** measures clock intervals. At 120 BPM, 1× is 500 ms on Transport and 125 ms on the default ByteBus. The panel shows the effective delay and any ESP limit. **LOOP** accumulates the selected Hz shift across repeats. **POST** shifts each outgoing repeat once. Existing projects open with Echo and ESP off.
- Select **OKIT** in **Lane Patch** or in a **Step Lock**. Go to **Samples** (F5) and open **OtisKit**. The **Factory kit** button fills all eight slots. You can also load a WAV, load a folder in filename order, or arm a capture directly into the selected slot. Capture from the **Capture and Banks** tab still writes to the stereo take.
- **Tracker** addressing maps MIDI 60–67 (C-4 through G-4) to slots 1–8 at unity pitch. Each additional group of eight notes transposes an octave. **ByteBus** addressing takes bits 0–2 from Register/Lookup and uses the tracker note for pitch. An optional slot offset wraps around the bank. Kit controls and step offsets are latched on each hit.
- Turn on **Expanded 16-slot kit** in OtisKit, or set `instruments.kit.expanded` to `true`. The default remains eight slots. Expanded addressing uses MIDI 60–75 at unity, or bits 0–3 in ByteBus mode. The total PCM budget is still 1,048,320 mono frames. In each entry of `instruments.kit.params`, `pan` ranges from −1 (left) to +1 (right). Give loaded slots the same `round_robin` group number (1–16) to rotate through them in slot order whenever you hit a group member. `tamer` mixes in a gentle 3.5 kHz low-pass to soften sharp transients. All three fields default to zero. See the [expanded kit example](examples/carbon/expanded-otis-kit.leviathan.json).
- Each lane picks a **velocity curve**. **Chip** (the default, as on the hardware) drops 0.375 dB per step, so velocity 94 is −18.75 dB and 52 is about −44 dB. **Soft** drops 0.125 dB per step, about 24 dB in all, so ordinary tracker dynamics stay audible. The step inspector and velocity tooltips show the gain on the lane's curve. Projects saved earlier load on Chip.
- **Raw output** and **Squared filter taper** (per kit lane). Clean output uses a 32-tap band-limited converter between the chip and output rates. It suppresses images when upsampling and filters before downsampling. Raw output keeps the original stair-step grit. The squared taper rolls off higher frequencies sooner than the linear K1 taper. Kits saved before these options load with both on.
- **REWORK** previews the capture's trim region or an OtisKit slot from Start to its end. Set the seed, fineness and amount, listen to A and B, and commit the result. A replacement or project reload invalidates a stale preview. Export includes committed audio. Preview audition plays from the monitor and stays outside the recorded and exported signal.
- Projects save as version 2 in the same `.leviathan.json` file. The new version stores the stereo take and mono kit slots as base64 little-endian signed 16-bit PCM with explicit rate and frame count. Version 1 files with numeric PCM still load.

## Clocked shader return

1. Put **OT2** on a lane as its patch or a step lock. In **Scene** (F6), select that lane under **Shader return to OT2**, then play. The return controls **FramePos** for both the built-in tables and captured frames.
2. Turn **Probes** to rotate eight numbered points on the feedback surface, and adjust **Threshold** until their bits respond. The filled markers show the last latched byte. **Routing** (F4) shows the input and held return for the destination lane. Custom WGSL uses the existing `byte_mask` uniform, and the CPU fallback uses the built-in field.
3. On each ByteBus edge, the tracker word goes through the **Lookup** selected in F4. Enable **Return → Lookup** to feed the held byte back through that lookup. The route starts from the lookup reset word in feedback mode. **Clear field** clears the visual history and releases the held frame address on the next edge.
4. **Record return from start** restarts the currently cued pattern or chain and records the word the audio engine holds on each pulse. **Keep take** or **Pause** finishes the capture. Save the project, then choose the corresponding pattern or chain in **WAV export**. A recorded take applies to its original destination lane, and the export holds its last setting past the recorded pulses.

The audio clock latches a probe result only on the next ByteBus edge, including when the transport follows MIDI clock. A late or missing result holds the last word, with the missed count shown in Scene. An on-time result takes one sixteenth note at the default four pulses per beat, or 125 ms at 120 BPM. The GPU copies eight texels asynchronously from its feedback target. WAV and stem export use the recorded clocked values.

### Replay the return in Rack

After keeping a take, choose its pattern or chain in **Export WAV…** and enable **Include shader ByteBus CV**. Enter a new folder path. The folder contains `master.wav`, `shader-bytebus.wav`, and any requested audio stems. The CV file uses ten discrete 32-bit float channels at the same sample rate and frame count as the master.

| WAV channel | Signal |
| --- | --- |
| 1–8 | Held word, least significant bit first |
| 9 | One-sample clock strobe on each pulse with a valid word, including `00` and repeats |
| 10 | One-sample reset strobe at the start and when the held word clears |

Play the file at its native sample rate with unity gain in a host that exposes its individual channels. For a software Rack patch, map `0.0` and `1.0` to `0 V` and `10 V`, combine channels 1–9 in order, and send the result to a clocked ByteBus receiver. Route channel 10 separately to the receiver's reset logic. If both strobes appear on the first sample, apply reset before latching the word. The clock continues across chain wraps and stays low during the tail while the data bits hold. [Rack ByteBus cable contract](https://github.com/JosiahAlanLee/Gorgon/blob/22b8d4f0d61e5955deae42f726d57a763b0d8968/spec/bytebus-output.md)

### Send the return live

Set `LEVIATHAN_SHADER_CV_OUT` to the exact name of an output device with at least twelve 32-bit float channels. From a macOS or Linux shell, use the loopback device's name in the launch command.

```bash
LEVIATHAN_SHADER_CV_OUT="My 16-channel loopback" cargo run -p leviathan-app --release
```

The transport strip shows the selected device, sample rate, and **Shader CV 3–12** when the stream opens. If the name is unavailable, the strip lists a few of the output names Leviathan found. Select a return lane in **Scene** (F6) and play.

When a CV output is selected, `LEVIATHAN_SHADER_CV_RATE` requests a specific client stream rate in Hz. Leave it unset to use the device's advertised default rate. The strip reports an error if the selected device cannot provide the requested rate.

On Linux, ALSA does not list PipeWire sinks by name, so select `PipeWire Sound Server`. It plays to the current default sink: make the twelve-channel loopback the default output before launching, and switch it back afterwards. This example uses a null sink on a 48 kHz graph (read the graph rate with `pw-metadata -n settings | grep clock.rate`).

```bash
pactl load-module module-null-sink sink_name=leviathan-cv channels=12 format=float32le rate=48000
pactl set-default-sink leviathan-cv
LEVIATHAN_SHADER_CV_OUT="PipeWire Sound Server" \
LEVIATHAN_SHADER_CV_RATE=48000 \
cargo run -p leviathan-app --release
```

Before pressing Play, confirm the stream reached the loopback: `pactl list sink-inputs` should show Leviathan's twelve-channel stream on `leviathan-cv`, not a physical interface. Routing one process with `PIPEWIRE_NODE=leviathan-cv` (plus `node.dont-fallback` / `node.dont-reconnect` in `PIPEWIRE_ALSA`) leaves the default untouched where WirePlumber honours the stream target, but WirePlumber 0.4.8 linked the stream to the default interface anyway, so check before playing.

With Leviathan playing, check the running driver node's **RATE** and the stream's negotiated **FORMAT** in `pw-top`. Match the client rate, active graph rate, loopback format, and Rack rate to preserve the one-sample strobes. If the graph runs at a different rate, recreate the example sink and relaunch at that rate. [PipeWire ALSA settings](https://docs.pipewire.org/page_man_pipewire-client_conf_5.html) · [pw-top fields](https://docs.pipewire.org/page_man_pw-top_1.html)

| Device channel | Signal |
| --- | --- |
| 1–2 | Stereo master |
| 3–10 | Held shader return, least significant bit first |
| 11 | One-sample publication clock |
| 12 | Separate one-sample reset |

For a Rack loopback, keep the device and Rack at the same sample rate and preserve channel order at unity gain. Combine device channels 3–11 in order into a clocked ByteBus input with rails of `0 V` and `10 V`. Route channel 12 separately. A pause holds the byte with the clock low. Reset or a route change clears the held word. **Clear field** releases it on the next clock edge and emits reset if a word was held. Physical CV playback depends on the interface's DC response and received pulse width.

## Custom WGSL Shaders & SoundLink UDP

- Drop any `.wgsl` file onto the window (or use **Load .wgsl** in **Scene** (F6)) to run custom ping-pong fragment shaders driven by Leviathan's 64-byte `VisualUniforms` and `prev_tex` feedback buffer.
- **Export Starter .wgsl** writes a documented template matching the `@group(0)` ABI, and saving edits on disk automatically hot-reloads the shader while keeping the last valid GPU pipeline running if validation fails (**Reset Built-In Shader** restores the default Möbius/PDE shader).
- Toggle **LINK** in the telemetry strip to stream eight lanes over native UDP v3 (`432` bytes, `127.0.0.1:9477` by default). Select a [six-lane compatibility mode](docs/SOUNDLINK_UDP_V1.md) for existing receivers.

## MIDI Input and Output

### Input

Select an input in the transport's **MIDI** menu (**Refresh MIDI** rescans input ports; **Off** disconnects). Holding MIDI notes auditions the active lane's instrument and cursor sound locks in real time, **MIDI REC** step-records incoming notes and velocities at the tracker cursor with full `Ctrl+Z` undo support, and MIDI `Start` / `Continue` / `Stop` messages synchronize transport playback.

- Incoming MIDI plays on its exact sample, one audio block after it arrives: a steady latency instead of up to a block of jitter. Leviathan asks the device for 256-frame blocks (about 5 ms at 48 kHz) and falls back to the device default.
- **Follow MIDI clock** (on by default) takes tempo from an incoming clock and stays phase-locked to the ticks counted since Start or Continue, so the transport does not drift against outboard gear. While a clock is running, Start and Continue wait for the next tick. The menu shows the clock's tempo.

### Output

In the MIDI menu's **Output** section, select one output port, choose **Clock + transport** and/or route the six sequencer lanes to **Channel 1–16**, then **Enable output** while paused with a working audio output. Sending clock requires **Follow MIDI clock** to be off. Output sends 24-PPQN MIDI clock, Start/Continue/Stop and Song Position Pointer, plus the evaluated sequencer notes and velocities. It follows swing, probability, FILL, ratchets, gate lengths, and mute/solo. It does not send incoming audition, tracker preview, or patch/DSP pitch and gate overrides.

Output settings are session-only and start off. Device/configuration changes, a successful project load, and **Panic** disarm it and release held notes. Shared channel/key routes sustain one note until all owning lanes release it. **Timing offset (ms)** adjusts scheduling by −100 to +100 ms against predicted audio playback; a negative advance is capped to available audio-buffer lead. Queue or audio-progress faults disarm output instead of replaying stale events. Hardware timing accuracy is unmeasured. See [MIDI output behavior, limits, and recovery](docs/MIDI_OUTPUT.md) before connecting a performance setup.

## Quick Start

```bash
# Verify strict no_std core & DSP crates, build all targets, and run unit tests
cargo check -p leviathan-core --no-default-features
cargo check -p leviathan-dsp --no-default-features
cargo test --workspace

# Launch the native Leviathan A/V workstation
cargo run --release -p leviathan-app
```

## Roadmap & Multi-Agent Coordination

- [UI specification](docs/UI_SPEC.md) documents the desktop workflow and follow-up prototypes.
- [ROADMAP.md](ROADMAP.md) — completed milestones (`M1`..`M9`) and completed Wave 1–2 workstreams (`T1`..`T10`) with owned files and acceptance criteria.
- [AGENTS.md](AGENTS.md) — architectural invariants, `#![no_std]` / lock-free RT audio rules, and pinned crate API notes (`eframe 0.31`, `cpal 0.17`, `midir 0.11`) for coordinating work across coding assistants.

## Source Provenance

Leviathan implements the public `BSD-3-Clause` normative specifications from `Gorgon/spec` and includes an attributed ES5505 chip core adapted from two BSD-3-Clause MAME files. [Source policy and attribution](CLEANROOM.md)
