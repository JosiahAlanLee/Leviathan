<h1 align="center">Leviathan</h1>

<p align="center">An eight-lane desktop tracker for making music, patching instruments and running live visuals.</p>

<p align="center">
  <img src="https://github.com/JosiahAlanLee/Leviathan/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status on main">
  <img src="https://img.shields.io/badge/license-BSD--3--Clause-3f6c70" alt="BSD 3-Clause license">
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
- Arrange stereo WAV loops and long takes on clip lanes and export them with the mix or as stems.
- Mix with stereo meters, EQ, Drive and sends, or wire effects such as the standalone stereo chorus in Patch Studio.
- Shape each track with a high-pass, sidechain compressor and stereo width with mono bass. [Lane dynamics](docs/LANE_DYNAMICS.md)
- Play [Kinetic Sculpture](docs/kinetic-sculpture.md) with a clock and a single voltage. Spring-coupled blades generate notes and drive a live 3D mesh.
- Play [Double Helix](docs/double-helix.md), a two-voice sequencer whose 512 plates set pitch, timing and timbre.
- Use control columns to automate sound and visuals, including live WGSL shaders.
- Save the session as one project file and export a WAV or individual stems.
- Master finished stereo WAVs from a JSON spec and render a loudness-matched comparison. [Mastering guide](docs/MASTERING.md)
- Queue exported WAVs into an album and publish it to your AT Protocol account through Imprint, with an offline preview first. [Album publishing](docs/ALBUM_PUBLISH.md)

## A look around

<p align="center">
  <img src="docs/media/landing/tracker.png" width="800" alt="Tracker grid with eight note lanes, control columns and a green playhead">
  <br><b>Tracker</b> · notes, velocities and control ramps on eight lanes
</p>

<table align="center">
  <tr>
    <td align="center" valign="top">
      <img src="docs/media/landing/mixer.png" width="307" alt="Lane mixer with active meters and a master EQ curve above the spectrum">
      <br><b>Mixer</b> · strips, stereo meters and master EQ
    </td>
    <td align="center" valign="top">
      <img src="docs/media/landing/patch-studio.png" width="423" alt="Patch Studio with a tempo-synced Delay wired into lane 2 and its inspector open">
      <br><b>Patch Studio</b> · wire a Delay into a tracker lane
    </td>
  </tr>
  <tr>
    <td align="center" valign="top">
      <img src="docs/media/landing/voice-trig.png" width="320" alt="Step inspector with an Acid Lead cutoff lock">
      <br><b>Voice / Trig</b> · lock a setting to one step
    </td>
    <td align="center" valign="top">
      <img src="docs/media/landing/scene.png" width="410" alt="Aquifer Swarm 3D shader running with the composition clock and audio scope">
      <br><b>Scene</b> · shader feedback follows the score
    </td>
  </tr>
  <tr>
    <td align="center" valign="top">
      <img src="docs/media/landing/song.png" width="350" alt="Five song-chain entries with the current entry marked">
      <br><b>Song</b> · play patterns in order
    </td>
    <td align="center" valign="top">
      <img src="docs/media/landing/wav-export.png" width="380" alt="WAV export dialog set to render the song chain at 48 kHz">
      <br><b>Export</b> · render a pattern or the whole chain
    </td>
  </tr>
  <tr>
    <td align="center" valign="top">
      <img src="docs/media/landing/routing.png" width="373" alt="Routing deck with a lane input and held ByteBus word">
      <br><b>Routing</b> · choose a lane input and inspect ByteBus
    </td>
    <td align="center" valign="top">
      <img src="docs/media/landing/drive.png" width="296" alt="Lane Drive menu set to Soft / Tape, 8 dB and a 0.30 mix">
      <br><b>Drive</b> · saturation and blend on a lane
    </td>
  </tr>
  <tr>
    <td align="center" valign="top">
      <img src="docs/media/landing/cz5000-voice.png" width="320" alt="CZ-5000 lane editor with Enable and Tone Mix checked, Tone B settings and expanded stereo chorus controls">
      <br><b>CZ-5000 Voice</b> · layer Tone B and set the lane chorus
    </td>
    <td align="center" valign="top">
      <img src="docs/media/landing/cz5000-patch-studio.png" width="410" alt="Patch Studio graph with the twin uPD933 instrument wired through standalone stereo chorus and a VCA to lane 4's audio return">
      <br><b>CZ-5000 Patch Studio</b> · route the two-core instrument through chorus to lane 4
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/media/landing/samples.png" width="800" alt="Waveform editor showing the starter loop rendered to WAV">
  <br><b>Samples</b> · open a WAV and mark its trim or splits
</p>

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

Open the [CZ-5000 demo](examples/cz5000-demo.leviathan.json) for a tracker
CZ voice with Tone B and a separate two-core Patch Studio instrument feeding
stereo chorus. The extension is a playable adaptation of the native CZ path,
with CZ-5000 emulation accuracy still unverified.

## Guides and reference

| Area | Read |
| --- | --- |
| Using it | [First session](docs/GETTING_STARTED.md) · [Keyboard shortcuts](docs/KEYBOARD_SHORTCUTS.md) · [Project and export reference](docs/REFERENCE.md) · [Meters, spectrum and EQ](docs/REFERENCE.md#meters-spectrum-and-eq) · [Probes](docs/PROBES.md) |
| Instruments | [ESQ-1 hybrid](docs/ESQ1.md) · [OPM FM](docs/FM4_OPM.md) · [OPZ FM](docs/FM4_OPZ.md) · [CZ](docs/CZ_8STAGE.md) · [CZ-5000 extension](docs/CZ5000.md) · [K2000 VAST](docs/K2000_VAST.md) · [Droid](docs/DROID_PORTS.md) · [Jungle sampler](docs/JUNGLE_SAMPLER.md) |
| Patch Studio | [Graph and modules](docs/MODULAR_PATCH_STUDIO.md) · [Disorder Resonator](docs/DISORDER_RESONATOR.md) · [Pickup looper](docs/PICKUP_LOOPER.md) · [Control lanes](docs/control-lanes.md) · [Named score controls](docs/score-controls.md) · [Performance morph](docs/PERFORMANCE_MORPH.md) |
| Visuals | [Prism Harp](docs/prism-harp.md) · [Shield](docs/shield.md) · [Composition clock](docs/visual-composition.md) · [Audio-reactive shaders](docs/AUDIO_SHADER_ANALYSIS.md) · [Custom WGSL](docs/REFERENCE.md#custom-wgsl-shaders--soundlink-udp) |
| Integration | [VCV Rack module](rack/README.md) · [MIDI](docs/MIDI_OUTPUT.md) · [SoundLink UDP](docs/SOUNDLINK_UDP_V1.md) · [ByteBus LAN](docs/BYTEBUS_LAN.md) · [UEFI Media Router](https://github.com/JosiahAlanLee/leviathan_media_router) · [ByteBus USB simulator](docs/BYTEBUS_USB.md) · [ByteBus Studio](docs/BYTEBUS_STUDIO.md) · [Heavy export](docs/HEAVY_PARITY.md) |
| Development | [Architecture and code map](docs/ARCHITECTURE.md) · [Project authoring](docs/WRITING_PROJECTS.md) · [UI specification](docs/UI_SPEC.md) · [Roadmap](ROADMAP.md) · [Contributing rules](AGENTS.md) |

<details>
<summary>More workflow and technical guides</summary>

| Area | Read |
| --- | --- |
| Using it | [Note entry and capture](docs/FLOW_ENTRY_CAPTURE.md) · [Waveform editing](docs/VISUAL_SAMPLER_SPEC.md) · [Patch and song undo](docs/FLOW_EDITING_HISTORY.md) |
| Instruments | [Bessel and Beater percussion](docs/PERCUSSION_REVIEW.md) · [K2600 KB3](docs/K2600_KB3.md) · [Live pitch splice](docs/H3000_LIVE_SPLICE.md) |
| Patch Studio | [Genesis signal chain](docs/GENESIS_MODULAR.md) · [Jungle modules](docs/JUNGLE_MODULAR.md) · [Resampling and capture](docs/FLOW_MODULAR_RESAMPLING.md) |
| Visuals | [Clocked shader return](docs/REFERENCE.md#clocked-shader-return) · [LumaKeyer design](docs/LUMA_KEYER.md) |
| Testing | [Physical testing checklist](docs/PHYSICAL_TESTING.md) · [Parameter provenance](docs/UI_SPEC.md#trace-a-parameter) |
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

See [movie export and projector setup](docs/visual-composition.md#desktop-movies-and-projectors) and the [command-line reference](docs/REFERENCE.md#command-line) for the
outputs and options.

## Under the hood

| Crate | Role |
| --- | --- |
| [leviathan-core](crates/leviathan-core) | Deterministic Score v3 timing, CV and ByteBus. |
| [leviathan-dsp](crates/leviathan-dsp) | Instruments, mixing and effects for the real-time audio path. |
| [leviathan-gpu](crates/leviathan-gpu) | Shader interface and software feedback. |
| [leviathan-app](crates/leviathan-app) | Native tracker, audio and MIDI I/O, project files and offline rendering. |

## License and provenance

Leviathan is licensed under [BSD-3-Clause](LICENSE). See
[Clean-room sources and attribution](CLEANROOM.md) for the specifications,
chip references and code provenance.
