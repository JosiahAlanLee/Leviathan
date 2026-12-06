<h1 align="center">Leviathan</h1>

<p align="center">An eight-lane desktop tracker for making music, patching instruments and running live visuals.</p>

<p align="center">
  <img src="https://github.com/JosiahAlanLee/Leviathan/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status on main">
  <img src="https://img.shields.io/badge/licence-BSD--3--Clause-3f6c70" alt="BSD 3-Clause licence">
  <img src="https://img.shields.io/badge/platforms-Linux%20%7C%20macOS%20%7C%20Windows-455775" alt="Linux, macOS and Windows">
</p>

<p align="center">
  <img src="docs/media/landing/hero.png" width="960" alt="Leviathan playing a pattern, with eight note lanes, an active playhead, stereo meters and an Aquifer Swarm 3D scene">
</p>

[Install from source](docs/INSTALL.md) · [Start your first session](docs/GETTING_STARTED.md) · [Read the reference](docs/REFERENCE.md)

## What it is

Leviathan is at version **0.1.0**. You build it from source.

- Write notes on eight tracker lanes and assemble patterns into a song chain.
- Play synths or load your own WAVs. Lock an instrument setting to a single step.
- Mix with stereo meters, EQ, Drive and sends, or wire your own effects in Patch Studio.
- Use control columns to automate sound and visuals, including live WGSL shaders.
- Save the session as one project file and export a WAV or individual stems.

## A look around

<table>
  <tr>
    <td>
      <img src="docs/media/landing/tracker.png" width="400" alt="Tracker grid with eight note lanes, control columns and a green playhead">
      <p align="center">Tracker · notes, velocities and control ramps</p>
    </td>
    <td>
      <img src="docs/media/landing/samples.png" width="400" alt="Waveform editor showing the starter loop rendered to WAV">
      <p align="center">Samples · open a WAV and mark its trim or splits</p>
    </td>
  </tr>
  <tr>
    <td>
      <img src="docs/media/landing/voice-trig.png" width="345" alt="Step inspector with an Acid Lead cutoff lock">
      <p align="center">Voice / Trig · lock cutoff to one step</p>
    </td>
    <td>
      <img src="docs/media/landing/mixer.png" width="400" alt="Lane mixer with active meters and a master EQ curve above the spectrum">
      <p align="center">Mixer · eight strips, stereo meters and master EQ</p>
    </td>
  </tr>
  <tr>
    <td>
      <img src="docs/media/landing/routing.png" width="400" alt="Routing deck with a lane input and held ByteBus word">
      <p align="center">Routing · choose a lane input and inspect ByteBus</p>
    </td>
    <td>
      <img src="docs/media/landing/drive.png" width="400" alt="Lane Drive menu set to Soft / Tape, 8 dB and a 0.30 mix">
      <p align="center">Drive · set saturation and blend on a lane</p>
    </td>
  </tr>
  <tr>
    <td>
      <img src="docs/media/landing/scene.png" width="400" alt="Aquifer Swarm 3D shader running with the composition clock and audio scope">
      <p align="center">Scene · shader feedback follows the score</p>
    </td>
    <td>
      <img src="docs/media/landing/patch-studio.png" width="400" alt="Patch Studio with a tempo-synced Delay wired into lane 2 and its inspector open">
      <p align="center">Patch Studio · wire Delay into a tracker lane</p>
    </td>
  </tr>
  <tr>
    <td>
      <img src="docs/media/landing/song.png" width="400" alt="Five song-chain entries with the current entry marked">
      <p align="center">Song · play patterns in order</p>
    </td>
    <td>
      <img src="docs/media/landing/wav-export.png" width="400" alt="WAV export dialog set to render the song chain at 48 kHz">
      <p align="center">Export WAV · render a pattern or your whole chain</p>
    </td>
  </tr>
</table>

## Install

There are no prebuilt downloads yet. With Git, stable Rust and the platform
dependencies installed, run these commands in Terminal or PowerShell.

```bash
git clone https://github.com/JosiahAlanLee/Leviathan.git
cd Leviathan
cargo run --release -p leviathan-app
```

CI builds and tests Linux, macOS and Windows. Development focuses on Linux
and macOS first. See the [step-by-step install guide](docs/INSTALL.md) for
dependencies and troubleshooting. Android is an [experimental preview](docs/ANDROID_PREVIEW.md).

## Your first five minutes

1. Press <kbd>Ctrl</kbd>+<kbd>O</kbd> (<kbd>Cmd</kbd>+<kbd>O</kbd> on macOS)
   and open [`examples/first-session.leviathan.json`](examples/first-session.leviathan.json).
2. Press <kbd>Space</kbd> to play. Watch the green playhead and the stereo meter.
3. Pause with <kbd>Space</kbd>. Press <kbd>F1</kbd>, click an empty note cell
   and press <kbd>Q</kbd> to enter a note.
4. Press <kbd>F3</kbd> for **Mixer** or <kbd>F6</kbd> for **Scene**. Play again
   to see the spectrum or the shader respond.
5. Choose **File** → **Save As…** to keep your edits in a new project file.

Follow the [15-minute guide](docs/GETTING_STARTED.md) to add a step lock, load
a sample, patch a Delay and export a mix.

## Guides and reference

| Area | Read |
| --- | --- |
| Using it | [First session](docs/GETTING_STARTED.md) · [Keyboard shortcuts](docs/KEYBOARD_SHORTCUTS.md) · [Project and export reference](docs/REFERENCE.md) · [Meters and EQ](docs/PROBES.md) |
| Instruments | [ESQ-1 hybrid](docs/ESQ1.md) · [OPM FM](docs/FM4_OPM.md) · [OPZ FM](docs/FM4_OPZ.md) · [CZ](docs/CZ_8STAGE.md) · [K2000 VAST](docs/K2000_VAST.md) · [Droid](docs/DROID_PORTS.md) · [Jungle sampler](docs/JUNGLE_SAMPLER.md) |
| Patch Studio | [Graph and modules](docs/MODULAR_PATCH_STUDIO.md) · [Pickup looper](docs/PICKUP_LOOPER.md) · [Control lanes](docs/control-lanes.md) · [Named score controls](docs/score-controls.md) · [Performance morph](docs/PERFORMANCE_MORPH.md) |
| Visuals | [Composition clock](docs/visual-composition.md) · [Audio-reactive shaders](docs/AUDIO_SHADER_ANALYSIS.md) · [Custom WGSL](docs/REFERENCE.md#custom-wgsl-shaders--soundlink-udp) |
| Integration | [MIDI](docs/MIDI_OUTPUT.md) · [SoundLink UDP](docs/SOUNDLINK_UDP_V1.md) · [ByteBus LAN](docs/BYTEBUS_LAN.md) · [ByteBus Studio](docs/BYTEBUS_STUDIO.md) · [Heavy export](docs/HEAVY_PARITY.md) |
| Development | [Project authoring](docs/WRITING_PROJECTS.md) · [UI specification](docs/UI_SPEC.md) · [Roadmap](ROADMAP.md) · [Contributing rules](AGENTS.md) |

<details>
<summary>More workflow and technical guides</summary>

| Area | Read |
| --- | --- |
| Using it | [Note entry and capture](docs/FLOW_ENTRY_CAPTURE.md) · [Waveform editing](docs/VISUAL_SAMPLER_SPEC.md) · [Patch and song undo](docs/FLOW_EDITING_HISTORY.md) |
| Instruments | [Bessel and Beater percussion](docs/PERCUSSION_REVIEW.md) · [K2600 KB3](docs/K2600_KB3.md) · [Live pitch splice](docs/H3000_LIVE_SPLICE.md) |
| Patch Studio | [Genesis signal chain](docs/GENESIS_MODULAR.md) · [Jungle modules](docs/JUNGLE_MODULAR.md) · [Resampling and capture](docs/FLOW_MODULAR_RESAMPLING.md) |
| Visuals | [Clocked shader return](docs/REFERENCE.md#clocked-shader-return) |
| Integration | [ByteBus control protocol](docs/BYTEBUS_CONTROL_PLANE.md) · [Android preview](docs/ANDROID_PREVIEW.md) |

</details>

## Command line

After a release build, run the binary from the checkout. These commands use the
starter project. In PowerShell, replace the executable with
`.\target\release\leviathan-app.exe`.

```bash
./target/release/leviathan-app --render-wav examples/first-session.leviathan.json mix.wav --chain
./target/release/leviathan-app --validate examples/first-session.leviathan.json
./target/release/leviathan-app --inspect examples/first-session.leviathan.json --summary
./target/release/leviathan-app --probe levels.json examples/first-session.leviathan.json --chain
```

See the [command-line reference](docs/REFERENCE.md#command-line) for the
outputs and options.

## Under the hood

| Crate | Role |
| --- | --- |
| [leviathan-core](crates/leviathan-core) | Deterministic Score v3 timing, CV and ByteBus. |
| [leviathan-dsp](crates/leviathan-dsp) | Instruments, mixing and effects for the real-time audio path. |
| [leviathan-gpu](crates/leviathan-gpu) | Shader interface and software feedback. |
| [leviathan-app](crates/leviathan-app) | Native tracker, audio and MIDI I/O, project files and offline rendering. |

## Licence and provenance

Leviathan is licensed under [BSD-3-Clause](LICENSE). See
[Clean-room sources and attribution](CLEANROOM.md) for the specifications,
chip references and code provenance.
