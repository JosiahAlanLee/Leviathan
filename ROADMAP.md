# Leviathan Roadmap & Multi-Agent Task Queue

Read [AGENTS.md](AGENTS.md) before picking up a ticket for `#![no_std]`, lock-free audio, and `BSD-3-Clause` clean-room invariants.

The [UI specification](docs/UI_SPEC.md) records the desktop workflow pass and the decisions to validate for future grid, sample, and performance controls.

## FPGA oscillator

2026-12-24 · Local on codex/native-fof at d78092a. Per-voice Muse banks in PERC and Canvas. No new shortcuts or AudioCommand variants.

2026-12-24 · Local on codex/native-fof at d0e3e20. Opt-in clocked ByteBus LUT rewriting in PERC and Canvas. No new shortcuts or AudioCommand variants.

2026-12-24 · Local on codex/native-fof at `f7e535e`. [FPGA and Muse ByteBus](docs/PERCUSSION_REVIEW.md#fpga-and-muse-bytebus) adds five 8× programs, Canvas and lamp banks. No new shortcuts or AudioCommand variants.

## Triadex Muse

2026-12-24 · Local on codex/native-fof at `bef08b4`. Per-route glide in Canvas and the PERC inspector. No new shortcuts or AudioCommand variants.

2026-12-23 · Local on codex/native-fof at `38a35f3`. [Muse lamp matrix](docs/PERCUSSION_REVIEW.md#triadex-muse) adds eight shared PERC routes and Linux Canvas controls. No new shortcuts or AudioCommand variants.

## Scanned synthesis

2026-12-23 · Local on codex/native-fof at `e1a915c`. [Scanned PERC](docs/PERCUSSION_REVIEW.md#scanned) supports five meshes, four scan paths and Linux Canvas controls. No new shortcuts or AudioCommand variants.

## Membrane FOF

2026-12-24 · codex/native-fof at `3799401`. Möbius seam correction, optional exciter matching, chain playback in the test harness and smaller project stack frames. No new shortcuts or AudioCommand variants.

2026-12-23 · Local on codex/native-fof at `2df4278`. Long grains, P6 vowel morph and cross-lane audio excitation including Aquifer Probes Dry. No new shortcuts or AudioCommand variants.

Local on codex/native-fof at `f026a1f`. [PERC guide](docs/PERCUSSION_REVIEW.md#membrane-fof) covers three formants, tracker locks and native WAV rendering. No new shortcuts or AudioCommand variants.

## Stereo VST3 hosting

- **Status**: Draft parameters/state/automation slice implemented on `feat/vst3-parameters-state` in [PR #344](https://github.com/JosiahAlanLee/Leviathan/pull/344), with code verified at `4a8308d87a47ad4e05a6f8441f643015ca3e0945`. Discovery, one stereo input/output bus, 32-bit processing, transport, latency, normalized parameters, versioned component/controller state, sample-offset automation and owner-thread teardown are implemented behind the format-neutral plugin API. Modulation/Motion CV, auxiliary buses, instruments and native editors remain unsupported and produce explicit errors. The original test effect passes workspace and runtime integration tests on Linux, macOS and Windows CI; commercial plug-ins and on-device testing remain unverified. No new keyboard shortcuts or `AudioCommand` variants. See [the plugin guide and limits](docs/PLUGINS.md#current-vst3-scope).

## Native CLAP editors in Canvas

In review on `codex/native-clap-editors` at `2c09a4f`. [Linux editor board](tools/sc-lanes/EDITORS.md) covers X11 embedding, macro learning and project-backed knob automation. No new keyboard shortcuts or `AudioCommand` variants.

## SuperCollider lanes and Canvas performance

In review in [PR #342](https://github.com/JosiahAlanLee/Leviathan/pull/342) at `2a3c8d0`. [Dedicated Digi 003 playback and preset bank](tools/sc-lanes/README.md) add optional private routing and configurable headroom. The SC mixer can select a compiled voice for subsequent triggers. Both servers reserve 64 MiB of real-time memory. No new shortcuts or AudioCommand variants.

In review on `codex/sc-canvas-automation` at `937f240`. [Linux audition and export](tools/sc-lanes/README.md) covers live CLAP controls, JACK returns, capture and offline rendering with beat-stamped SynthDef gestures. No new keyboard shortcuts or AudioCommand variants.

## Learnable performance CC mappings

- **Status**: In review on `feat/midi-controller-learn`. [Learn performance CC mappings](docs/MIDI_OUTPUT.md#learn-performance-cc-mappings) adds project-persistent channel/CC mappings for morph and A/B snapshot selection, with conflict replacement and project validation. No new keyboard shortcuts or `AudioCommand` variants.

## Visual dependency tracing

Implemented in `a73f78ce1d4b`. [Trace visual dependencies](docs/visual-composition.md#trace-visual-dependencies) covers draft and applied paths, cable loops and local frame history. No new shortcuts or `AudioCommand` variants.

## Visual bus inspector

Implemented in `dea3f51e1a2d`. [Inspect applied buses](docs/visual-composition.md#inspect-applied-buses) covers current frames, delayed inputs and full-resolution viewing. No new shortcuts or `AudioCommand` variants.

## Unit-aware macro displays

Implemented in `148edf6952de`. [Read macro units](docs/UI_SPEC.md#read-macro-units) covers selected controls across 17 engines in the lane editor, step locks, summaries and provenance. No new keyboard shortcuts or `AudioCommand` variants.

## External MIDI activity

Implemented in `92f7ce916954`. [Monitor external MIDI](docs/MIDI_OUTPUT.md#monitor-external-midi) shows the six device paths, clock and sensing counts and per-port message history. No new shortcuts or `AudioCommand` variants.

## Live cable activity

Implemented in `c9eebea099b2`. [Read live cable activity](docs/UI_SPEC.md#read-live-cable-activity) covers audio, CV, gate and ByteBus readings in signal traces and the patch canvas. No new shortcuts or `AudioCommand` variants.

## Signal tracing

Implemented in `4e114195ae46`. [Trace a signal](docs/UI_SPEC.md#trace-a-signal) shows the selected lane’s configured routes and highlights patch cables for a lane or module. No new shortcuts or `AudioCommand` variants.

## Parameter provenance

Implemented in `d8765b7e5418`. [Trace a parameter](docs/UI_SPEC.md#trace-a-parameter) compares the selected step with playback for voice macros and lane mixer targets. [Physical testing checklist](docs/PHYSICAL_TESTING.md) tracks device and rehearsal checks. No new shortcuts or `AudioCommand` variants.

## Tracker indicators and step summaries

Implemented in `023e29c9008f`. [Read a tracker step](docs/UI_SPEC.md#read-a-tracker-step) covers the grid marks, hover details, selected step summary and indicator key. No new shortcuts or `AudioCommand` variants.

## Kinetic Sculpture

Implemented in `39eb2910bd0e`. [Kinetic Sculpture](docs/kinetic-sculpture.md) sequences a bank of bells from 256 spring-coupled blades and shares the motion with live and exported meshes. No new shortcuts or `AudioCommand` variants.

## Prism Harp

Implemented in `a23de76be1d6`. [Prism Harp](docs/prism-harp.md) couples seven resonating strings to a playable strip, a Scene shader and Mesh modulation in live playback and native movie export. No new shortcuts or `AudioCommand` variants.

## Armature Wave 6 — Model studio

Implemented in `50d8d73a16d7`. [Model studio](docs/mesh.md#model-studio) adds interactive lathe, sweep and loft editing with a private rest-pose viewport, local undo and explicit staging into Visual Patch Studio. No new shortcuts or `AudioCommand` variants.

## Double Helix

Implemented in `db3ae0bac7ef`. [Double Helix](docs/double-helix.md) scans two strands of 256 plates in Patch Studio. A Mesh pass follows the clock and resonance in live playback and movie export. No new shortcuts or `AudioCommand` variants.

## Armature Wave 5 — Live shader materials

Implemented in `fbebc5b523a0`. [Bus textures](docs/mesh.md#live-shader-materials) add three mapping modes, color feedback and live material modulation to animated surfaces. No new shortcuts or `AudioCommand` variants.

## Armature Wave 4 — Articulated meshes

Implemented in `b06658ccaca3`. [Rigid clips](docs/mesh.md#articulated-meshes) follow the visual clock, held poses or a visual lane, including live morphs. No new shortcuts or `AudioCommand` variants.

## Armature Wave 3 — Mesh modulation

Implemented in `51c92d2ace71`. Four [mesh modulation](docs/mesh.md#mesh-modulation) routes per bus use existing visual lanes, morph snapshots and audio analysis. No new shortcuts or `AudioCommand` variants.

## Armature Wave 2 — Static recipe import and generation

Implemented in `901106eff5b7`. [Mesh recipes](docs/mesh.md#armature-recipes) support lathe, sweep, loft, translated copies and coil generation. No new shortcuts or `AudioCommand` variants.

## Armature Wave 1 — Mesh sources

Implemented in `c8f6d7b1948a`. [Mesh sources](docs/mesh.md) add depth-tested indexed geometry to the four visual buses and desktop movie export. No new shortcuts or `AudioCommand` variants.

## Unified performance actions

Implemented in `5717d3d5d3e4`. [Take selection](docs/PERFORMANCE.md#keep-part-of-an-improvisation) lets performers mark passes and copy ranges to Song without losing the full take. Generic MIDI note 91 and the original Launchpad’s bottom-right pad toggle marks. No new keyboard shortcuts or `AudioCommand` variants.

Implemented in e4dd81a0. [Performance](docs/PERFORMANCE.md) shares transport, launch, lane mix, Fill and morph actions between desktop controls and a dedicated generic MIDI input. Observer launches retain their guarded queue policy. Includes a hardware-free burst rehearsal. No new keyboard shortcuts or AudioCommand variants.

Implemented in c16412ff. The original Launchpad profile adds eight pattern banks and optional LED feedback from performance state. No new keyboard shortcuts or AudioCommand variants. Physical hardware verification is pending.

Implemented in 12fe56cf. [Capture order](docs/PERFORMANCE.md#turn-a-rehearsal-into-a-song) turns performed pattern starts into editable Song entries, with repeat counts, boundary mutes, Fill and chain overrides. Generic MIDI note 90 and original Launchpad bottom pad 7 toggle capture. No new keyboard shortcuts or AudioCommand variants.

Implemented in d1d82561. [Performance gestures](docs/PERFORMANCE.md#rehearse-a-gesture) records morph targets, snapshot pairs, audible lanes and Fill within each pass. Song playback and chain exports share the same timing. Adds AudioCommand::SetGestures for immutable tracks. No new shortcuts.

Worker stack follow-up in cb3d1d40 and a8b30e95. Initialize the BEND tank and release voices in caller storage while keeping the 384 KiB worker test. No new shortcuts or audio commands.

Project stack follow-up in 06c17cfc. Copy patterns directly into bank slots during audio preparation and project snapshots. The 384 KiB project round-trip test remains unchanged. No new shortcuts or audio commands.

## Process clips and seeking

Implemented in `0c89cd797b68`. [Process clips](docs/UI_SPEC.md#process-clips-and-seeking) score Kinetic Sculpture and Double Helix by entry and add a row jog mark with restart, carry and audible lead-in. Added `AudioCommand::SeekSong`. No new keyboard shortcuts or hardware bindings.

## Visual arrangement timeline

Implemented in `27d59d979751`. [Song timeline](docs/UI_SPEC.md#arrange-and-audition-a-section) shows proportional entries, notes, scene and gesture curves, and scheduled inputs for a selected Patch Studio process. Shift-click extends a range. New transport commands are `AudioCommand::CueEntry` and `AudioCommand::ReleaseSection`. No new keyboard shortcuts.

## Song pattern variations

Implemented in `34c601d548c7`. [Song variations](docs/UI_SPEC.md#make-a-variation-of-a-loop) mark shared entries and allow independent copies, relinking and direct tracker editing. No new shortcuts or `AudioCommand` variants.

## Desktop workspaces · phase 1

Implemented in f8232f04. [Desktop workspaces](docs/UI_SPEC.md#desktop-workspaces) groups the existing editors by task and adds Performance and Output beside the score. No new shortcuts or AudioCommand variants.

Implemented in 7ab13171. [Studio first sound](docs/UI_SPEC.md#hear-a-lane-and-patch-it) adds searchable instruments, C-4 audition, direct bank assignment and an undoable delay starter on an empty graph. Reuses PreviewStep and SetLanePatch. No new keyboard shortcuts or AudioCommand variants.

Next, check the transition from pattern playback to a song render with first-time users. Verify the detached editor on a second monitor and audition through hardware.

## Image controls

Implemented in 6685509b. [Image controls](docs/visual-composition.md#image-controls) maps picture measurements to the clocked shader return and performance morph. Existing ShaderReply carries compact measurements. No new shortcuts or AudioCommand variants.

## Release folder

Implemented in a40540e4. [Release folder](docs/visual-composition.md#release-folder) adds desktop and CLI export from one master. No new shortcuts or AudioCommand variants.

## Song scenes

Implemented in e610afc1. [Song scenes](docs/visual-composition.md#song-scenes) adds reusable two-curve envelopes over repeated chain entries. No new shortcuts or AudioCommand variants.

## Visual Wave 7

Implemented in 14fbf8f9. [Desktop movies and projectors](docs/visual-composition.md#desktop-movies-and-projectors) adds offline MP4 export and an independent output window. Double-click toggles projector fullscreen and Escape closes the focused projector. No new global shortcuts or AudioCommand variants.

## Visual Wave 6

Implemented in 56dffd25. [Visual Patch Studio](docs/visual-composition.md#visual-patch-studio) adds bus editing, row locks, visual morph targets and output transitions. No new shortcuts or AudioCommand variants.

## Visual Wave 5

Implemented in c5ea8a53. [Fields and 3D](docs/visual-composition.md#fields-and-3d) adds GPU Physarum, marbling, four mathematical fields and four ray-marched solids. No new shortcuts or AudioCommand variants.

## Visual Wave 4

Implemented in dca907a0. [Texture and simulation](docs/visual-composition.md#texture-and-simulation) adds three simulations, neighbourhood filters, pixel sorting and analogue video effects. No new shortcuts or AudioCommand variants.

## Visual Wave 3

Implemented in a7164e7d. [Two-input processing](docs/visual-composition.md#two-input-processing) adds a second timed image input, coordinate transforms, modulation, colour and compositing. No new shortcuts or AudioCommand variants.

## Visual Wave 2

Implemented in bbc13203. [Procedural sources](docs/visual-composition.md#procedural-sources) adds twelve generators with per-bus controls and tracker modulation. No new shortcuts or AudioCommand variants.

## Visual Wave 1

Implemented in f7ba33f9. [Multipass feedback](docs/visual-composition.md#multipass-feedback-wgpu) adds four routed GPU buses, selectable resolution, RGBA16F and tick delays. No new shortcuts or AudioCommand variants.

## Yaman / Petwo

Implemented in 06ecc31d. [Offline renderer](docs/YAMAN_PETWO.md) for the undoubled Air duets at 133.3 BPM with MIDI and stroke export. No new shortcuts or AudioCommand variants.

## Sigil Reader

Implemented in e820a28c. [Sigil Reader](docs/SIGIL.md) adds eight Air name paths, a Patch Studio preset and a paired Dream example. No new shortcuts or AudioCommand variants.

## Enochian Watchtower

Implemented in eda73262. [Watchtower](docs/WATCHTOWER.md) adds four ByteBus tables, a Dream feedback loop, a Patch Studio preset and a controlled render. No new shortcuts or AudioCommand variants.

## Namagiri Dream

Implemented in a28f7f0b. [Dream](docs/DREAM.md) adds clocked phrase memory, a Patch Studio preset and a stereo example. No new shortcuts or AudioCommand variants.

## Moving Lines

- [24c36ba](https://github.com/JosiahAlanLee/Leviathan/commit/24c36bad590c1225aa985f66a09ed1d781a64cbe) adds [Yarrow and Kamea](docs/MOVING_LINES.md), a Namagiri preset and a reproducible stereo example. No new shortcuts or AudioCommand variants.

## ByteBus USB hardware bridge

- [6749112](https://github.com/JosiahAlanLee/Leviathan/commit/67491120f9715d997b00d6769dc4e5a017a2905d) adds [Observer inputs and end-of-burst launches](docs/BYTEBUS_OBSERVER.md). New AudioCommand::ObserverLaunch, no new shortcuts.

- [b2ed283](https://github.com/JosiahAlanLee/Leviathan/commit/b2ed2831652cf9c2f2a3b40de4c5b9d608f18034) adds the [USB protocol draft and offline simulator](docs/BYTEBUS_USB.md) for one or two four-bit devices. No new shortcuts or audio commands.

## Chain repeats and conditional fills

- [feafb58](https://github.com/JosiahAlanLee/Leviathan/commit/feafb5822cf4429b5986777b9351c1845576fafb) adds [entry passes and scheduled fills](docs/FLOW_EDITING_HISTORY.md#repeat-counts-and-conditional-fills) with [Fourth Answer](examples/chain-fills.leviathan.json). No new shortcuts or audio commands.

## 24-bit WAV delivery

- [0d3595e](https://github.com/JosiahAlanLee/Leviathan/commit/0d3595e23a6d356c485cb17a16841d66181a4a13) adds desktop and CLI PCM24 output, deterministic mastering dither, quick statistics and an [Exchange starting preset](docs/mastering/exchange.json). No new shortcuts or audio commands.

## Reusable automation phrases

- [725feae](https://github.com/JosiahAlanLee/Leviathan/commit/725feae) links control rows across patterns with two source ranges, transforms, undo and local copies. See [Vespers](examples/automation-phrases.leviathan.json) and [controls](docs/control-lanes.md). No new shortcuts or audio commands.

## Mix buses and FX returns

- [9b5462a](https://github.com/JosiahAlanLee/Leviathan/commit/9b5462a4a9bd33ba7062258b3ab04c71fbea769d) adds [four stereo groups, return strips and post-insert stems](docs/MIX_BUSES.md). New audio command `SetMixBuses`. No new shortcuts.
- [1e18156](https://github.com/JosiahAlanLee/Leviathan/commit/1e18156b4a14873e2e2c1f49157661dbe307c600) adds [20 bus and return targets](docs/MIX_BUSES.md#automation) to control lanes, linked phrases and morph snapshots. No new shortcuts or audio commands.
- [f23d1f0](https://github.com/JosiahAlanLee/Leviathan/commit/f23d1f02b799f5a75f61d89963db338354b4e841) adds [stereo convolution](docs/MIX_BUSES.md#convolution-return), embedded IRs, six automation targets and a wet stem. New audio command `SetConvolution`. No new shortcuts.
- [f6d1c69](https://github.com/JosiahAlanLee/Leviathan/commit/f6d1c69cc94221066191e0dce64a029a9a85fe28) adds [rhythmic gain](docs/MIX_BUSES.md#rhythmic-gain) with independent timing and automatable depth on all seven strips. No new shortcuts or audio commands.
- [fb99e5e](https://github.com/JosiahAlanLee/Leviathan/commit/fb99e5ee68e8f79b40c9eb4a3260c6b1227145e9) adds [tuned resonators](docs/MIX_BUSES.md#tuned-resonators) on all seven strips with automatable wet amount. No new shortcuts or audio commands.
- [4cfc407](https://github.com/JosiahAlanLee/Leviathan/commit/4cfc407b4661b1c9732e36dc87040cda31bcee7c) moves saved bus settings off the project stack. The 384 KiB round-trip test now includes an active resonator bank. No new shortcuts or audio commands.
- [775cc4f](https://github.com/JosiahAlanLee/Leviathan/commit/775cc4fda9c71a8e326f9cc8aedd10d84feb2918) adds [per-strip parametric EQ and parallel insert mix](docs/MIX_BUSES.md#parametric-eq-and-parallel-processing) with seven automation targets. No new shortcuts or audio commands.

## Voicing memory

- [16bb5ff](https://github.com/JosiahAlanLee/Leviathan/commit/16bb5ff) adds a project bank of 16 four-string voicings, one-column Cathedral recall and [a playable example](examples/voicing-memory.leviathan.json). No new shortcuts or audio commands.

## Cathedral and the FX cartridge host

- [fc76cc7](https://github.com/JosiahAlanLee/Leviathan/commit/fc76cc79586d03987b133ea4656a010b76f84253) adds eight live programs, dual shimmer, a tunable four-string bank and a dedicated stereo feedback return. Includes [Vespers](examples/cathedral.leviathan.json) and the [cartridge guide](docs/CATHEDRAL.md). No new shortcuts or audio commands.

## Waveset and Tau Transform

- [8616b8f](https://github.com/JosiahAlanLee/Leviathan/commit/8616b8f591793515a57b0b618040210854f1bcff) adds stereo cycle processing and five independently timed layers of two-source transformation to Patch Studio. Includes [Glass Relay](examples/waveset-tau.leviathan.json) and a [patching guide](docs/WAVESET_TAU.md). No new keyboard shortcuts or audio commands.

## GENDYN stochastic oscillator

- Implemented in [`8bf9018`](https://github.com/JosiahAlanLee/Leviathan/commit/8bf9018cfa8011965ebed75854995f7b25d957ed). Machine 36 and Patch Studio share seeded height and duration walks with optional ByteBus steering. No new audio commands or shortcuts. [Controls](docs/GENDYN.md) and [Twelve Hinges](examples/gendyn-demo.leviathan.json).

## ByteBus Studio reload reliability

- Implemented in [`91fa892`](https://github.com/JosiahAlanLee/Leviathan/commit/91fa892). The relay detects saves during startup and keeps the active graph on invalid endpoint types or excessive JSON nesting. No new shortcuts or audio commands.

## Aggregate synthesis

- [8dc4afa](https://github.com/JosiahAlanLee/Leviathan/commit/8dc4afabc264a61554e128fee80faef4519b4019) adds optional moving partials. Up to 32 peaks follow pitch while keeping their first map and ByteBus assignments. No new shortcuts or audio commands.

- Implemented in [1d60f03](https://github.com/JosiahAlanLee/Leviathan/commit/1d60f035956ee401df3f622986a6ec4347a6264a). Patch Studio can resynthesize 32 stereo bands with two editable maps, ByteBus octave selection, spectrum hold and harmonic retuning. Two preallocated nodes per patch. Reuses existing shortcuts and audio commands. [Patching guide](docs/AGGREGATE.md) and [playable example](examples/aggregate-demo.leviathan.json).

## Disorder Resonator

- **Native module — implemented** in [`56cc5b1`](https://github.com/JosiahAlanLee/Leviathan/commit/56cc5b138bd10fede529517d047cc0e304f06a9e) on `feat/disorder-resonator`. Patch Studio gains two bounded 32-site resonator bodies with Chain, Ring and Grid topology, seeded detuning, spatial stereo excitation and pickups, named controls/morphs, saved settings and live site-energy telemetry. Tracker pitch/gate/velocity drive the starter patch; all strikes share their node's existing tail. The default output is explicitly dual mono, and pickup separation is an authored stereo change with 5 ms smoothing. Original finite Hermitian DSP uses norm-preserving split rotations and amplitude RT60; it does not implement the reviewed `openai/math` infinite-lattice proofs or claim a new synthesis principle. All four local Linux gates passed on base main `b096620`, with zero warnings: 1,795 tests passed, zero failed, four existing ignored. Native/WAV/stem comparisons are sample-exact at 44.1/48/96 kHz; headless editor interaction and paused-reset behavior are covered. Optimized probes record zero heap activity in measured render/edit/reset windows, with scheduling outliers retained in the results. Reuses graph/project/telemetry commands and existing shortcuts. [Behavior, provenance, numerical limits and verification](docs/DISORDER_RESONATOR.md), [playable example](examples/disorder-resonator-demo.leviathan.json).

## CZ-5000 Extension and MN3209-Inspired Chorus

- **Native adaptation — implemented** in [`5959cbc`](https://github.com/JosiahAlanLee/Leviathan/commit/5959cbcb89abfc6fc9c641c6a8244baa32d2535a): existing CZPD gains an opt-in native Tone B and stereo chorus, preserving full eight-stage A/B programs, step macros, saved settings and native WAV/stems. Patch Studio adds two bounded two-core CZ nodes and four standalone stereo choruses, with named controls/morphs and explicit single-Gate/CV allocation. Uses the current in-place heap construction; adds zero bytes to SynthRack. Existing disabled CZ WAVs are byte-identical across three backends. All four local Linux gates passed with zero compiler warnings: 1,763 tests passed, zero failed, four existing ignored. Native GUI editing, capacity limits, transport and exact save/reload were exercised; an optimized throughput probe is included. Reuses `SetCz` and existing graph/project commands; no new audio commands or shortcuts. The chorus is an authored fractional-delay effect, and full hardware/Heavy parity is not claimed. [Behavior, provenance, stereo routing, resource bounds and verification](docs/CZ5000.md), [playable example](examples/cz5000-demo.leviathan.json).

## ESQ-1 Patch Studio modules

- Implemented in [`2c6bbeb`](https://github.com/JosiahAlanLee/Leviathan/commit/2c6bbebe35647412236b05f39814e33341070445). [Five independent modules](docs/MODULAR_PATCH_STUDIO.md#esq-1-modules) expose the oscillator bank with DCA mix and raw taps, stereo filter, signed envelope, LFO and DCA4/pan. No new shortcuts or audio commands.

## ESQ-1 Hybrid Synth

- **Native integration — implemented** in [`885c192`](https://github.com/JosiahAlanLee/Leviathan/commit/885c192f9a4d4b883ad1dbd4cc75f0a77ecbc942): ESQ1 is appended as machine 34, with eight tracker macros, a complete shared patch editor, named controls/morphs, saved performance sources, and native WAV/stem export. Patch Studio adds two fixed-capacity eight-voice nodes with independent patches and explicit ByteBus mode opt-in. Includes eight procedural presets, a playable example, stereo release tails, starter DSP corrections and lifecycle/export regressions. Adds `AudioCommand::SetEsq1`; no new keyboard shortcuts. Existing Space/Shift+Space is claimed before focused buttons can alter notes while controlling transport. Hardware parity and an ESQ Heavy implementation remain unestablished. [Behavior, provenance, resource bounds and verification](docs/ESQ1.md).

## Heavy Native Processing

- **Static processor parity — implemented** in [`3e71a9d`](https://github.com/JosiahAlanLee/Leviathan/commit/3e71a9d706431f33c56b0b384b8aed22e16d3edc): lane/master EQ and Drive, native floating-point BEND Space and Echo, feedback Drive, and composed return routing now generate real Pd/C++ processing. The verified target is matching input PCM, static settings, 48 kHz scalar processing, and ESP off. Adds 58 native-versus-generated PCM comparisons, host-contract checks, and required Heavy CI including complete-score compilation/rendering. All four local Linux gates passed on main `2379599` with zero compiler warnings: 1,573 tests passed, 0 failed, 4 existing ignored. No new keyboard shortcuts or `AudioCommand` variants. Existing exports change audibly when regenerated; native playback arithmetic is retained. [Behavior, host requirements, evidence and remaining parity work](docs/HEAVY_PARITY.md).

## Leviathan Droid Rust Ports

- **Classic voices — implemented** in [`b34c708`](https://github.com/JosiahAlanLee/Leviathan/commit/b34c708cf76344375cc677c843ddc3a5111a89c9): Folded phase, two-operator FM, Inharmonic and Phase feedback become compact machines 24–27 with eight macros, SoundLocks, named controls/morph, persistence and native WAV/stem export. Original C++ oscillator observations provide reference tests; bounded retrigger fading and spillover preserve note/control lifecycle. Heavy preflight explicitly rejects these unsupported models. Reuses existing lane/project commands and shortcuts. All four local Linux gates passed with zero warnings: 1,475 tests passed, 0 failed, 4 existing ignored, including 16 new Droid tests. [Behavior, provenance, verification and staged scope](docs/DROID_PORTS.md).
- **Dynamic graph sources — implemented** in [`be8f9fc`](https://github.com/JosiahAlanLee/Leviathan/commit/be8f9fcbea8e78d31e00b492598784998c272b5f): Resonator lattice, Coupled phase, Neural spectrum and Recurrent spectrum become compact machines 28–31 and a shared Patch Studio synth node. Preserves the source shapers, DC removal and filter; lane-owned 16/32-sample control clocks and 100 Hz recurrent history survive notes and release overlap. Adds factory-model, graph and complete-voice C++ reference fixtures, saved node parameters, named controls/morphs, native exports and explicit Heavy rejection. All four local Linux gates passed against main `c390076`, with zero warnings: 1,531 tests passed, 0 failed, 4 existing ignored, including 31 added tests. Reuses existing graph/lane/project commands and shortcuts; no new `AudioCommand` variants. [Behavior, source comparisons and verification](docs/DROID_PORTS.md#stage-2-dynamic-sources-and-the-programmable-graph).
- **Memory sources — implemented** in [`ae7d920`](https://github.com/JosiahAlanLee/Leviathan/commit/ae7d92006e6df36b95357424833efa102dc6d75f): Granular memory and Spectral imprint become compact machines 32–33 and additional Droid Graph sources. Eight shared host-owned rolling banks provide explicit Hold/Record/Overdub routing, mono capture, causal reads, constant-time clear and source generation handling. Adds saved capture controls, a Droid memory window, source C++ fixtures and a separate memory voice demo. Native export rebuilds session-only memory from saved routes; live/export comparisons are sample-exact at 44.1/48/96 kHz. All four local Linux gates passed on main `2379599`, with zero warnings: 1,586 tests passed, 0 failed, 4 existing ignored, including 21 added tests. Adds `AudioCommand::SetDroidMemory` and `AudioCommand::ClearDroidMemory`; existing shortcuts apply. [Workflow, capture gain/stereo, persistence limits and verification](docs/DROID_PORTS.md#stage-3-granular-memory-and-spectral-imprint).
- **Next stage — planned**: Droid ROM/Twin compatibility and remaining programmable-source coverage. Preserve distinct Droid behavior without replacing existing OTIS/OT2 engines. Custom model loading and the broader Droid performance/routing format remain outside the completed stages. The source reference is `Leviathan_Droid` at `455a9a3`.

## Eight Tracker Lanes

- **Implemented in `3f69e02`**. Project version 5 saves eight lanes, and versions 1–4 load with two empty lanes. `Tab` and `Shift+Tab` cycle through the new lanes, and `Alt+7` / `Alt+8` mute them. Add Shift to solo. Existing audio commands carry the expanded lane arrays and masks.

## MIDI Output

- **Live MIDI output — implemented** in [`0b68b05`](https://github.com/JosiahAlanLee/Leviathan/commit/0b68b057dac0383b7619e6714d4d94f98d59717b) on `feat/midi-output`: one explicitly selected output port, optional 24-PPQN clock/transport and eight sequencer note routes, session-only settings, paused/audio-device enable checks, held-note cleanup and visible disarm on queue or audio-progress faults. Sender deadlines use predicted audio playback plus a signed timing offset; an advance is capped once per callback while preserving event spacing. The existing MIDI menu gains Output controls and Panic. Adds `AudioCommand::InstallMidiOutput`; no new keyboard shortcuts. All four local Linux gates passed with zero compiler warnings: 1,427 tests passed, 0 failed, 4 existing ignored, including 58 new MIDI regressions. Native Xvfb/PulseAudio smoke covered the menu and nonmodal device-error path; no virtual/physical MIDI loop or hardware timing measurement was available. [Behavior, limits, and verification](docs/MIDI_OUTPUT.md).

## Mixer Meters, Probes and EQ

- **Implemented** in `e577bd9` and `c8dcf21`. Mixer and Patch Studio taps share stereo meters with WAV export, headless analysis and opt-in live JSON. Lane and master EQ start bypassed. Adds `AudioCommand::InstallProbeStream`, `AudioCommand::SetProbeSelection` and `AudioCommand::SetMixerEq`. [CLI and project format](docs/PROBES.md).

## Drive and Patch Studio Mixing

- **Implemented** in `c76a54d`. Drive is available on lane strips, the master, echo feedback and in Patch Studio. Patch Studio adds stereo gain and mixing, per-lane return modes and a Séance Freeze gate. Offline probe schema 2 reports rolling meter maxima. Adds `AudioCommand::SetMixerDrive`. Existing keyboard shortcuts apply. All four Linux gates passed with warnings denied and 1,476 tests passed, with four ignored. [Behavior and demo](docs/PROBES.md#drive-and-patch-studio).

## Project Authoring Shortfalls

- BEND Space gain and trim landed in `8a7ad5b` and `a5845be`. FM Percussion Punch, the 20 Hz sampler/SubBass cutoff and the ANS fade are in `06a0f7b`, `e989f3d`, `2cf9b7d` and `b0f8ed1`. Fractional lane sweeps and score LFOs are in `a94f6dc` and `2e88ef6`. Short-array loading, tied-window warnings and one-line CLI errors are in `0e2b59c`, `68bf60b` and `e478e93`. The Mixer sends `AudioCommand::SetLaneSweeps` after a sweep edit. [Agent authoring workflow](docs/WRITING_PROJECTS.md#writing-projects-as-an-agent).

## Composition Control PR Series

- **Named control runtime — implemented** in [`13111c8`](https://github.com/JosiahAlanLee/Leviathan/commit/13111c8874f2ac235b6b9ae7c06f726779bda807): eight bounded score lanes, stable targets, native parameter overlays, persistent node IDs and per-node Free/Composition policy. Reuses existing pattern/project commands; no new keyboard shortcuts. [Runtime semantics](docs/score-controls.md).

- **Tracker control editing — implemented** in [`de1d0c4`](https://github.com/JosiahAlanLee/Leviathan/commit/de1d0c48f2b1ae5bd2526bf8914f2a19d1b0a84b): C1–C8, named target and source inspectors, shared undo, typed system clipboard and missing-target feedback. Ctrl/Cmd+C/X/V and Delete act on selected control cells; no new `AudioCommand` variants. [Editing workflow](docs/control-lanes.md).

- **Visual composition clock — implemented** in [`f2f417c`](https://github.com/JosiahAlanLee/Leviathan/commit/f2f417c0bc9ad1a9aa8e37c462a2413ce941db53): audio-owned 60 Hz visual snapshots, bounded catch-up, visible overflow recovery, visual Reset and version-4 persistence. Adds `AudioCommand::SetVisualMode` and `AudioCommand::InstallVisualStream`; no new keyboard shortcuts. [Clock and limits](docs/visual-composition.md), [native verification](docs/CONTROL_NATIVE_VERIFICATION.md), [demonstration project](examples/control-lanes-demo.leviathan.json).

The original branch-stack verification passed all four Linux gates with zero warnings (1,125 tests passed, three ignored); that historical result is recorded in the linked native report. PRs #153/#154 were merged into feature branches and were absent from main at `a9535d8`.

- **Main integration** — implemented in [`ed3e6b3`](https://github.com/JosiahAlanLee/Leviathan/commit/ed3e6b3d3a3ae9ec26b3ec73d7afe8432fa6dc9e) on `fix/land-score-composition`: restores #153/#154 with their provenance, keeps aligned and floating controls in the shared pattern history, extends the catalog to current control domains, and captures visual morph/audio-analysis/optical inputs per composition tick. Existing shortcuts and the two documented visual-stream commands remain unchanged. [Integration behavior and current regression results](docs/COMPOSITION_INTEGRATION_REVIEW.md).

## Native Workflow Review Remedies

- **Optical capture and controls** — implemented in [`e40c8e7`](https://github.com/JosiahAlanLee/Leviathan/commit/e40c8e706b2cad8dc9a6551c2577a577c658df4d), with the Android export guard in [`800125e`](https://github.com/JosiahAlanLee/Leviathan/commit/800125ec854e7239ccd4871ec68068ef9f6b49ce) ([PR #174](https://github.com/JosiahAlanLee/Leviathan/pull/174)): Master capture includes optical audio without monitor audition; scanner and guides follow audio-resolved score/morph parameters; offline exports reject unsupported live optical with a capture workflow. No new shortcuts or `AudioCommand` variants. [Behavior and focused regression results](docs/OPTICAL_REVIEW_FIXES.md).

- **Session editing safety** — implemented in [`b1b55f7`](https://github.com/JosiahAlanLee/Leviathan/commit/b1b55f709731b0256106a27a306ddf832bc99936) ([PR #172](https://github.com/JosiahAlanLee/Leviathan/pull/172)), with restored-editor integration on `fix/land-score-composition`: Unicode-safe morph snapshot names, shared validation before saving and after loading, shared aligned/floating control gesture undo with keyboard coalescing and no-op preservation, and visual-roll snapshot unit conversion. Existing undo/redo shortcuts apply; no new `AudioCommand` variants. [Behavior and focused regressions](docs/SESSION_SAFETY_REVIEW_FIXES.md).

- **Implemented** in [`2e5f332`](https://github.com/JosiahAlanLee/Leviathan/commit/2e5f332f8103fd65de4e2ac3cd620ef5130394fd): tracker keyboard ownership, native block clipboard, editing bounded by active Rows, and an optional WAV end fade. Tab/arrows and Ctrl/Cmd+C/X/V retain their documented actions; no new `AudioCommand` variants. See the [native regression checks and local gate results](docs/GUI_WORKFLOW_VERIFICATION.md).

- **DSP integrity fixes** — implemented in [`2cce74c`](https://github.com/JosiahAlanLee/Leviathan/commit/2cce74c9a63c09bd117d20de687942d425bcd8c7) ([PR #173](https://github.com/JosiahAlanLee/Leviathan/pull/173)): transparent dry inserts, independent stereo wet processing, final-source insert routing, looper clock/retrigger continuity, and stereo-power shader analysis. Existing sonic and source-tap changes are explicit in [DSP integrity corrections](docs/DSP_INTEGRITY_REVIEW_FIXES.md). No new keyboard shortcuts or `AudioCommand` variants.

## Creative Flow PR Series

- **Runtime health and routing** — implemented in [`5486df3`](https://github.com/JosiahAlanLee/Leviathan/commit/5486df3ef337ad2e22e12187d7f1d245d176b21b): observed callback/frame budgets, cumulative render timing and miss counts, and fixed-capacity compiled node-input routes with exact-output regression checks. No new keyboard shortcuts or `AudioCommand` variants. [Behavior and verification](docs/FLOW_RUNTIME_HEALTH.md).

- **Editing history** — implemented in [`b9c15de`](https://github.com/JosiahAlanLee/Leviathan/commit/b9c15de02f6415331ed824f1831bb56c0d8a0d79): independent bounded patch/song histories, grouped gestures and numeric edits, reversible ANS plate edits, and paused song-entry operations. Existing Ctrl/Cmd+Z and redo shortcuts follow the active editor; no new `AudioCommand` variants. [Behavior and verification](docs/FLOW_EDITING_HISTORY.md).

- **Modular resampling** — implemented in [`5af6206`](https://github.com/JosiahAlanLee/Leviathan/commit/5af6206ae467a771f6b330078ca34e05e9c36a6d): stereo Master mix and Modular aux capture, candidate audition, explicit Keep/Discard, and stale-destination protection. Reuses audition/take/kit commands; no new keyboard shortcuts or `AudioCommand` variants. [Behavior and verification](docs/FLOW_MODULAR_RESAMPLING.md).

- **Host efficiency** — implemented in [`89c43c8`](https://github.com/JosiahAlanLee/Leviathan/commit/89c43c844c05149c725559b869f2367003156528): node layout updates avoid audio graph installs, feedback targets retain their egui bindings, and a full telemetry queue skips snapshot assembly. No new keyboard shortcuts or `AudioCommand` variants. [Behavior and verification](docs/FLOW_EFFICIENCY.md).

- **Entry, capture and wiring** — implemented in [`70cb9b5`](https://github.com/JosiahAlanLee/Leviathan/commit/70cb9b555d95430d056d0c460446f912e45edd3b): paused note-entry previews and selected-step audition; actual-rate capture preflight; explicit stereo/mono destinations; retryable rejected cables with replace/sum feedback. Reuses `PreviewStep` on desktop; no new keyboard shortcuts or command variants. [Behavior and verification](docs/FLOW_ENTRY_CAPTURE.md).

## Completed Baseline (M1–M9 — Commit `27f1057`)

- [x] **M1–M2**: Cargo workspace, `BSD-3-Clause` [CLEANROOM.md](CLEANROOM.md), and Linux/macOS/Windows GitHub Actions CI (`0` warnings).
- [x] **M3**: `#![no_std]` `leviathan-core` — Score v3 `Pattern` / `NoteCell` / `SoundLock`, `lowbias32` probability, `1V/oct` CV, 9-channel `ByteBus`, and 336-byte `#[repr(C)]` `SoundLinkPacket`.
- [x] **M4–M6**: `#![no_std]` `leviathan-dsp` — 7-machine zero-allocation rack including 4-bank `UQ16.16` variable-clock sampler (`sampler.rs`) and 4-operator FM synth (`fm.rs`) with 8 per-step `SoundLock` slots.
- [x] **M7**: Clean-room RIFF/WAV loader (`8`/`16`/`24`-bit PCM & `32`-bit float) and runtime drag-and-drop bank inspector (`wav.rs`, `sampler_ui.rs`).
- [x] **M8**: Fast keyboard tracker navigation (`Arrows`, `PgUp`/`PgDn`, `Home`/`End`, `Tab`), 2-octave piano entry (`Z`–`M` / `Q`–`P`), hex velocity (`00`–`7F`), and `AIR` step entry.
- [x] **M9**: 64-step `EditHistory` (`Ctrl+Z`/`Ctrl+Y`/`Ctrl+Shift+Z`), `Shift+Arrows`/`Shift+Click`/`Ctrl+A` block selection, `Ctrl+C`/`X`/`V` block copy/cut/paste, `±1`/`±12` semitone transpose (`Ctrl+Up`/`Down`), and lock-free `AudioCommand::SetPattern` sync (`tracker_edit.rs`, `tracker_keys.rs`, `main.rs`).

## Wave 1 Completed Tickets (T1–T6)

### `T1` — Hardware `wgpu` Ping-Pong Feedback Render Pipeline
- **Status**: `DONE` (640×360 `Rgba8Unorm` ping-pong `wgpu` pipeline in `gpu_view.rs` with `FeedbackSurface` CPU fallback)
- **Owned Files**: `crates/leviathan-gpu/src/lib.rs`, `crates/leviathan-app/src/gpu_view.rs`, `crates/leviathan-app/src/main.rs`

### `T2` — Versioned Project Save / Load (`.leviathan.json`)
- **Status**: `DONE` (merged in PR #1 — atomic `.leviathan.json` save/open with embedded `SampleBank` PCM and strict validation)
- **Owned Files**: `crates/leviathan-app/src/project.rs`, `crates/leviathan-app/src/session_ui.rs`, `crates/leviathan-app/src/main.rs`

### `T3` — Multi-Pattern Bank & Quantized Live Song Chain
- **Status**: `DONE` (merged in PR #1 — 16-pattern bank, per-pattern `0.25x`..`4x` playback rates, 64-entry `PatternChain`, and quantized `SongPlayer` launches)
- **Owned Files**: `crates/leviathan-core/src/song.rs`, `crates/leviathan-app/src/audio.rs`, `crates/leviathan-app/src/session_ui.rs`

### `T4` — Step Conditions (`Prob`, `Fill`, `Gate`, `Rate`) & Visual Automation Inspector
- **Status**: `DONE` (`inspector_ui.rs` step conditions, pattern length/rate controls, row automation sliders, and drag-coalesced undo)
- **Owned Files**: `crates/leviathan-app/src/inspector_ui.rs`, `crates/leviathan-app/src/audio.rs`, `crates/leviathan-app/src/main.rs`

### `T5` — `#![no_std]` Stereo Master Bus (Delay, Soft-Clip Limiter & Peak Telemetry)
- **Status**: `DONE` (merged in PR #2 — `#![no_std]` stereo ping-pong delay, DC blocker, linked soft-knee limiter, and atomic peak meters)
- **Owned Files**: `crates/leviathan-dsp/src/master.rs`, `crates/leviathan-dsp/src/lib.rs`, `crates/leviathan-app/src/master_ui.rs`, `crates/leviathan-app/src/main.rs`

### `T6` — Non-Blocking `SoundLinkPacket` Loopback UDP Bridge
- **Status**: `DONE` (non-blocking 336-byte little-endian `SoundLinkPacket` UDP loopback sender in `link.rs` with top-bar toggle)
- **Owned Files**: `crates/leviathan-app/src/link.rs`, `crates/leviathan-app/src/main.rs`

## Wave 2 Completed Tickets (T7–T10)

### `T7` — Lock-Free Per-Lane Mute & Solo Controls (`M` / `S` Toggles & Shortcuts)
- **Status**: `DONE` (merged in PR #3 — 6-bit `audible_mask`, click-free `SynthRack` gain slew, `Alt+1..6` / `Alt+Shift+1..6` / `Alt+0` shortcuts, and `#[serde(default)]` persistence)
- **Owned Files**: `crates/leviathan-dsp/src/lib.rs`, `crates/leviathan-app/src/lane_mix.rs`, `crates/leviathan-app/src/audio.rs`, `crates/leviathan-app/src/tracker_keys.rs`, `crates/leviathan-app/src/project.rs`, `crates/leviathan-app/src/main.rs`

### `T8` — Clean-Room Offline WAV Bounce & Per-Lane Stem Export
- **Status**: `DONE` (merged in PR #3 — background worker `16-bit PCM` & `32-bit IEEE float` stereo WAV master and 6-lane stem export with atomic staging writes)
- **Owned Files**: `crates/leviathan-app/src/export.rs`, `crates/leviathan-app/src/export_ui.rs`, `crates/leviathan-app/src/wav.rs`, `crates/leviathan-app/src/session_ui.rs`, `crates/leviathan-app/src/main.rs`

### `T9` — External MIDI Input (Live Audition, Step Record & MIDI Transport)
- **Status**: `DONE` (merged in PR #4 — lock-free `midir` input, multi-message chord/running-status/realtime packet framer, live audition, undo-backed `MIDI REC`, and `Start`/`Continue`/`Stop` sync)
- **Owned Files**: `Cargo.toml`, `crates/leviathan-app/Cargo.toml`, `crates/leviathan-app/src/midi.rs`, `crates/leviathan-app/src/audio.rs`, `crates/leviathan-app/src/main.rs`

### `T10` — Custom User WGSL Shader Loading, Validation & Live Hot-Reload
- **Status**: `DONE` (`STARTER_SHADER_TEMPLATE_WGSL`, `wgpu` validation error scopes, `.wgsl` drag-and-drop, `0.5s` mtime hot-reload with last-valid pipeline retention, and `#[serde(default)]` project persistence)
- **Owned Files**: `crates/leviathan-gpu/src/lib.rs`, `crates/leviathan-app/src/gpu_view.rs`, `crates/leviathan-app/src/sampler_ui.rs`, `crates/leviathan-app/src/project.rs`, `crates/leviathan-app/src/main.rs`

## Wave 3 Completed Tickets (T11-T14)

**Recommended Parallel Split**:
- **Zero-Overlap Pair (`T13` + `T14`)**: `T13` (`leviathan-gpu` / `gpu_view.rs` `@group(1)` audio waveform & band texture) and `T14` (`tracker_edit.rs` / `smf.rs` / `gen_ui.rs` generative pattern tools & `.mid` import/export) touch disjoint subsystems with neither modifying `project.rs`, `leviathan-core`, or `leviathan-dsp`.
- **Core vs. DSP Pair (`T11` + `T12`)**: `T11` (`leviathan-core` / `inspector_ui.rs` swing, microtiming & ratchets) and `T12` (`leviathan-dsp` / `sampler.rs` stereo lane mixer & sampler loop/trim) own separate crates (`leviathan-core` vs. `leviathan-dsp`); either pairs cleanly in parallel with `T13` or `T14`, while `T11` and `T12` both add `#[serde(default)]` fields to `project.rs` and should rebase cleanly when combined.

### `T11` — Pattern Swing, Step Microtiming (`Nudge`) & Ratchet Retriggers
- **Status**: `DONE`
- **Controls**: Pattern **Swing** and step **Nudge** / **Retrig** use the existing `SetPattern` and `SetCell` commands and edit history.
- **Owned Files**: `crates/leviathan-core/src/lib.rs`, `crates/leviathan-core/src/song.rs`, `crates/leviathan-app/src/inspector_ui.rs`, `crates/leviathan-app/src/session_ui.rs`, `crates/leviathan-app/src/project.rs`, `crates/leviathan-app/src/main.rs`
- **Goal**: Add hardware-tracker groove and sub-step articulation—per-pattern **Swing** (`50%`..`75%` delaying odd rows without changing total bar length), per-step **Microtiming Nudge** (`micro_offset: i8` in `-24..=24` sub-ticks, `-50%`..`+50%` of a row), and per-step **Ratchet / Retrigger Count** (`retrig: u8` in `1..=4` evenly spaced gate & voice re-fires across the step).
- **Scope & Constraints**:
  - Preserve `#![no_std]` and zero heap allocations in `leviathan-core`.
  - Default `Pattern.swing` (`0.5`), `NoteCell.micro_offset` (`0`), and `NoteCell.retrig` (`1`) via `#[serde(default)]` so all pre-`T11` `.leviathan.json` files load unchanged, and validate bounds strictly in `project::ProjectFile::into_project`.
  - Evaluate swing, micro-offsets, and intra-step ratchet re-gates inside `SongPlayer` / `PatternEvaluator` so live `cpal` audio, `CvFrame` shader triggers, `SoundLinkPacket` UDP output, and offline `export.rs` WAV bounces all inherit groove and ratchets automatically.
  - Expose pattern `Swing` in `session_ui.rs` and step `Nudge` / `Retrig` sliders in `inspector_ui.rs` with drag-coalesced `EditHistory` undo support.
- **Acceptance Criteria**:
  - `#![no_std]` unit tests in `leviathan-core` verifying bar-invariant swing timing, `1..=4` ratchet gate re-fires within a single step, bounded negative/positive microtiming offsets across row boundaries, and `#[serde(default)]` `.leviathan.json` round-trip in `project.rs`; `0` workspace compiler warnings.

### `T12` — 6-Lane Stereo Pan / Send Mixer & `VarSampler` Trim / Loop Controls
- **Status**: `DONE`
- **Controls**: **Lane Mixer** and sampler **Start**, **End**, and **Sustain Loop** use `AudioCommand::SetLaneChannels` and `SetSampleRegion`.
- **Owned Files**: `crates/leviathan-dsp/src/lib.rs`, `crates/leviathan-dsp/src/sampler.rs`, `crates/leviathan-app/src/lane_mix.rs`, new `crates/leviathan-app/src/mixer_ui.rs`, `crates/leviathan-app/src/sampler_ui.rs`, `crates/leviathan-app/src/audio.rs`, `crates/leviathan-app/src/export.rs`, `crates/leviathan-app/src/project.rs`, `crates/leviathan-app/src/main.rs`
- **Goal**: Upgrade the 6-lane audio rack from fixed mono-summed center gain to a real per-lane stereo mixer (**Level** `0.0..=1.25`, constant-power **Pan** `-1.0..=+1.0`, and per-lane **Delay Send** `0.0..=1.0`), and add per-bank **Start / End Trim** (`0.0..=1.0`) plus **Forward Sustain Loop** to the 4-bank `UQ16.16` `VarSampler`.
- **Scope & Constraints**:
  - Keep `leviathan-dsp` strictly `#![no_std]` and allocation-free, slewing per-lane level/pan/send with one-pole smoothing (`~3–5 ms`) so live mixer tweaks never click.
  - Wrap `VarSampler` `UQ16.16` phase between `trim_start..trim_end` frames when `loop_enabled` is true while the lane gate remains active, clamping safely when `trim_end <= trim_start`.
  - Mirror lane mixer parameters and bank trim/loop metadata across `AudioCommand` (`rtrb`), `AudioProject`, and `export.rs` (so master & stem WAV bounces reflect lane level/pan/send and sampler trim/loops identically), and persist via `#[serde(default)]` in `.leviathan.json` with `is_finite()` range validation.
  - Render trim start/end markers on the 64-bin waveform preview in `sampler_ui.rs`.
- **Acceptance Criteria**:
  - `#![no_std]` unit tests verifying constant-power pan law (`-1.0`, `0.0`, `+1.0`), `VarSampler` trim bounds and sustain loop wrap without buffer overrun, offline `export.rs` stereo pan parity, and legacy `.leviathan.json` `#[serde(default)]` loading; `0` workspace compiler warnings.

### `T13` — Real-Time `@group(1)` Audio Waveform & Band-Envelope Texture (`audio_tex`) for WGSL Shaders
- **Status**: `DONE`
- **Owned Files**: `crates/leviathan-gpu/src/lib.rs`, `crates/leviathan-app/src/gpu_view.rs`, `crates/leviathan-app/src/audio.rs`, `crates/leviathan-app/src/main.rs`
- **Goal**: Feed live real-time stereo audio waveform samples and smoothed frequency-band energy envelopes from `RtAudioWorker` into a `256×2` `Rgba8Unorm` GPU texture (`audio_tex`) at `@group(1) @binding(0)` so built-in and custom `.wgsl` shaders can draw true audio oscilloscopes and spectrum-reactive visuals, plus a compact waveform scope toggle in the side panel.
- **Scope & Constraints**:
  - Zero heap allocations on the `cpal` callback: accumulate a fixed `Copy` `256`-sample decimated stereo waveform + 4-band SVF/one-pole magnitude row inside `RtAudioWorker` and ship snapshots over the existing `rtrb` `AudioTelemetry` ring.
  - Bind `audio_tex` (`256×2` `Rgba8Unorm` updated per frame via `queue.write_texture`) at **`@group(1) @binding(0)`** (`PipelineLayout` `[&bgl_group0, &bgl_group1]`) so **100% of existing `T10` `@group(0)`-only custom `.wgsl` shaders continue to compile and run unmodified**, while shaders declaring `@group(1) @binding(0) var audio_tex: texture_2d<f32>;` gain live waveform (`uv.y = 0.25`) and band-spectrum (`uv.y = 0.75`) sampling.
  - Update `STARTER_SHADER_TEMPLATE_WGSL` comments/optional example and keep headless CPU `FeedbackSurface` fallback working when `cc.wgpu_render_state` is `None`.
- **Acceptance Criteria**:
  - Unit tests verifying deterministic `256×2` waveform/band texel packing from synthetic stereo frames, `validate_wgsl_contract` acceptance of both `@group(0)`-only (`T10`) and `@group(0)` + `@group(1)` shaders, and headless `FeedbackViewport` rendering; `0` workspace compiler warnings.

### `T14` — Generative Tracker Tools (Euclidean Fill, Ramp Interpolation, Scale Lock) & Clean-Room `.mid` SMF Import / Export
- **Status**: `DONE` (`9c1e840`, `b8e9ba2`). Euclidean fill, `Ctrl/Cmd+I` velocity/automation ramp, live & selection `ScaleLock`, and clean-room Type-0/Type-1 `.mid` SMF import/export with `0xF8..=0xFE` real-time skip.
- **Owned Files**: `crates/leviathan-app/src/tracker_edit.rs`, `crates/leviathan-app/src/tracker_keys.rs`, new `crates/leviathan-app/src/smf.rs`, new `crates/leviathan-app/src/gen_ui.rs`, `crates/leviathan-app/src/main.rs`
- **Goal**: Add fast tracker composition power-tools (**Euclidean step generator** `E(pulses, steps, rotation)`, **Linear Ramp Interpolation** `Ctrl/Cmd+I` across selected `VEL` or visual automation `Z`/`Roll`/`Fbk` ranges, and **Scale-Lock pitch quantizer**) alongside clean-room Standard MIDI File (`.mid`, SMF Type-0 / Type-1) pattern & chain import/export for DAW interoperability.
- **Scope & Constraints**:
  - Implement SMF (`MThd` / `MTrk` + variable-length quantity `VLQ` delta-times, `NoteOn`/`NoteOff`, tempo meta-event `0xFF 0x51`) in pure clean-room Rust in `smf.rs` with **zero new Cargo dependencies** and bounded input-file size (`<= 2 MiB`) + malformed-header safety.
  - Every generative edit (Euclidean fill, velocity/automation linear interpolation, scale quantize, and `.mid` pattern import) must push a single `EditHistory` snapshot beforehand so `Ctrl+Z` / `Ctrl+Y` cleanly undoes/redoes the entire operation and syncs `AudioCommand::SetPattern`.
- **Acceptance Criteria**:
  - Unit tests verifying Bjorklund Euclidean rhythm distribution (`E(3,8)`, `E(5,16)` with rotation), linear velocity/automation ramp endpoints, scale-quantization mapping, `EditHistory` single-step undo, and lossless SMF `.mid` export -> import round-trip (note pitches, velocities, row positions, and BPM); `0` workspace compiler warnings.
## Wave 4 Active Backlog (T15–T18 — Dynamic Lane Patching & Clean-Room Synth Pool)

> **Coordination & Sequencing Note**: Land **`T15` first** so `MachineSpec` and per-lane `LanePatch` routing are in place on `main`. Once `T15` merges, **`T16` (`cz.rs`), `T17` (`pvx.rs`), and `T18` (`vast.rs`)** live in separate `#![no_std]` submodules under `crates/leviathan-dsp/src/` and can be picked up in parallel by GPT and Gemini without UI file conflicts. Strictly uphold `CLEANROOM.md` (`BSD-3-Clause`): implement DSP from mathematical/behavioral specifications only — never copy or translate GPL-3.0 VCV Rack / community plugin code or AGPL wrapper modules (`Machinemodule` / `Monomodule`).

### `T15` – Dynamic Per-Lane Instrument Assignment (`LanePatch`) & `#![no_std]` `MachineSpec` Registry
  - **Status**: `DONE` (`17daad7`, `0b04362`, `16e5383`, `83fc175`, `0dfbc12`, `86ea8d0`, `8c45040`, `fb83cca`, `c424aed`). `#![no_std]` `MachineSpec` registry, per-lane `LanePatch` `.leviathan.json` persistence, lock-free `AudioCommand::SetLanePatch`, table-driven UI patch inspector & tracker badges, and dynamic `{lane}-{slug}.wav` stem export.
  - **Owned Files**: `crates/leviathan-core/src/lib.rs`, new `crates/leviathan-dsp/src/spec.rs`, `crates/leviathan-dsp/src/lib.rs`, `crates/leviathan-app/src/project.rs`, `crates/leviathan-app/src/audio.rs`, `crates/leviathan-app/src/locks_ui.rs`, `crates/leviathan-app/src/mixer_ui.rs`, `crates/leviathan-app/src/export.rs`, `crates/leviathan-app/src/main.rs`
  - **Goal**: Decouple the 6 tracker lanes (`NUM_LANES = 6`) from fixed default machines (`0..5`) so any lane can host any `MachineKind` in the synth pool with its own lane-level base patch (`LanePatch`), while per-step `SoundLock`s layer masked parameter locks or step-level machine swaps on top.
  - **Scope & Constraints**:
    - Add a `#![no_std]` `MachineSpec` table in `crates/leviathan-dsp/src/spec.rs` defining each `MachineKind`'s stable wire slug/ID, 4-char tracker badge, display name, and 8 macro parameter descriptors (`name` + normalized `default` in `0.0..=1.0`) so downstream `T16`–`T18` voices require zero hardcoded UI edits.
    - Introduce `LanePatch { pub machine: MachineKind, pub params: [f32; SOUND_PARAMS] }` per lane, defaulting lanes `0..5` to `[KickDrum, FourOpFm, SubBass, NoiseWash, VarSampler, AcidLead]` via `#[serde(default)]` so all pre-`T15` `.leviathan.json` projects load seamlessly.
    - Resolve voice parameters in `SynthRack` by starting from `lane_patch.params`, overriding slots where `(lock.mask & (1 << i)) != 0`, and selecting `MachineKind` from `lock.machine >= 0` override else `lane_patch.machine`; add lock-free `AudioCommand::SetLanePatch` that resets transient filter/envelope state cleanly on machine change without RT allocations.
    - Add per-lane machine dropdown + 8 base-patch macro sliders in the UI, drive tracker column badges and `export.rs` stem filenames (`stem_{lane}_{slug}.wav`) from `MachineSpec`, and sync `ReplaceProject` / offline WAV export.
  - **Acceptance Criteria**:
    - Unit tests verifying two lanes assigned to the same `MachineKind` (e.g. dual `FourOpFm` or `ChordStab`) render independent voice states and distinct base patches in both real-time `SynthRack` and offline `export.rs`, masked step `SoundLock` overrides preserve unlocked base knobs, pre-`T15` `.leviathan.json` files deserialize cleanly, `#![no_std]` checks pass on `leviathan-core` and `leviathan-dsp`, and workspace builds with `0` compiler warnings.

### `T16` – Clean-Room `CzPhaseDist` Synth Voice (`CZishLab` Phase-Distortion Archetype)
  - **Status**: `IMPLEMENTED` (`494c5fb`). Select `CZPD` in Lane Patch or Step Lock. Lane changes use `SetLanePatch`.
  - **Owned Files**: new `crates/leviathan-dsp/src/cz.rs`, plus enum/table registration in `crates/leviathan-dsp/src/spec.rs` & `crates/leviathan-dsp/src/lib.rs`
  - **Goal**: Expand the assignable instrument pool with `MachineKind::CzPhaseDist` (`"CZPD"`), a `#![no_std]` Casio CZ / `uPD933`-style dual-line phase-distortion voice inspired by the clean-room `CZishLab` specification.
  - **Scope & Constraints**:
    - Implement pure mathematical `#![no_std]` phase-warp transfer functions (`Saw`, `Square`, `Pulse`, `DoubleSine`, `SawPulse`, and windowed `Reso1..3` sync-cosine waveforms), dual-line mix/detune + optional ring/noise modulation, and dedicated DCW + DCA envelopes in `cz.rs` with zero external or GPL code.
    - Register 8 `MachineSpec` macros: `Wave A`, `Wave B / Mix`, `DCW Depth`, `DCW Decay`, `Amp Attack`, `Amp Release`, `Ring / Noise`, `Detune`.
    - Zero heap allocations and compact inline per-voice state (`<= 256` bytes per lane).
  - **Acceptance Criteria**:
    - Unit tests in `cz.rs` verifying bounded finite output across all waveform indices and MIDI pitches `0..=127`, harmonic enrichment as `DCW Depth` sweeps `0.0 -> 1.0`, clean behavior under `T11` `retrig` ratchets, `MachineSpec` registration, `--no-default-features` `#![no_std]` compilation, and `0` compiler warnings.

### `T17` – Clean-Room `PolivoksSub` Synth Voice (`PVXLab` Duophonic / Filter-Drive Archetype)
  - **Status**: `IMPLEMENTED` (`494c5fb`). Select `PVX2` in Lane Patch or Step Lock. Lane changes use `SetLanePatch`.
  - **Owned Files**: new `crates/leviathan-dsp/src/pvx.rs`, plus enum/table registration in `crates/leviathan-dsp/src/spec.rs` & `crates/leviathan-dsp/src/lib.rs`
  - **Goal**: Add `MachineKind::PolivoksSub` (`"PVX2"`), a `#![no_std]` dual-oscillator subtractive/cross-FM voice with switchable aggressive lowpass/bandpass op-amp filter saturation inspired by the clean-room `PVXLab` specification.
  - **Scope & Constraints**:
    - Implement pure `#![no_std]` PolyBLEP dual oscillators (saw/pulse/triangle + sub/noise blend), Osc2->Osc1 cross-FM & hard-sync amount, nonlinear LP/BP op-amp slew/feedback filter that remains unconditionally finite at full resonance, and punchy filter/amp envelopes in `pvx.rs` with zero GPL code.
    - Register 8 `MachineSpec` macros: `Osc Wave / Mix`, `Detune / Interval`, `Cross-FM / Sync`, `Cutoff`, `Resonance`, `LP/BP & Drive`, `Env Mod`, `Decay`.
    - Zero heap allocations and compact inline per-voice state (`<= 256` bytes per lane).
  - **Acceptance Criteria**:
    - Unit tests in `pvx.rs` verifying unconditional `is_finite()` stability at maximum resonance + cross-FM across MIDI notes `12..=120`, measurable spectral shift between LP and BP modes, `MachineSpec` registration, `--no-default-features` `#![no_std]` compilation, and `0` compiler warnings.

### `T18` – Clean-Room `VastFunSynth` Voice (`Vastish` 3-Block Pipeline & `FUN` Combinator Archetype)
  - **Status**: `IMPLEMENTED` (`494c5fb`). Select `VAST` in Lane Patch or Step Lock. Lane changes use `SetLanePatch`.
  - **Owned Files**: new `crates/leviathan-dsp/src/vast.rs`, plus enum/table registration in `crates/leviathan-dsp/src/spec.rs` & `crates/leviathan-dsp/src/lib.rs`
  - **Goal**: Add `MachineKind::VastFunSynth` (`"VAST"`), a `#![no_std]` Kurzweil VAST-inspired 3-block algorithm voice with selectable 2-input `FUN(a, b)` nonlinear modulation combinators drawn from the clean-room `Vastish` behavioral model.
  - **Scope & Constraints**:
    - Implement pure `#![no_std]` 3-stage DSP algorithms chaining Oscillator -> Nonlinear Shaper (`Wrap`, `Fold`, `Quantize`, `AllpassComb` with bounded `<= 256`-sample buffer) -> Multimode SVF, driven by selectable `FUN(env, lfo_or_vel)` equations (`(a+b)/2`, `a*b`, `sin(pi*a)*b`, diode/logistic map, stepped S&H) in `vast.rs` — strictly excluding any AGPL/GPL external code.
    - Register 8 `MachineSpec` macros: `Algorithm`, `Warp / Drive`, `FUN Equation`, `FUN Depth`, `LFO Rate`, `Cutoff`, `Resonance`, `Amp Decay`.
    - Add a compile/unit-test stack-budget assertion `core::mem::size_of::<SynthRack>() < 262_144` so 6 multi-engine `VoiceState` lanes + 64 KB `SampleBank` stay comfortably under Windows' 1 MB thread stack.
  - **Acceptance Criteria**:
    - Unit tests in `vast.rs` verifying distinct bounded non-silent output across algorithms and `FUN` equations, `is_finite()` stability under high fold/comb settings, `size_of::<SynthRack>() < 262_144` assertion passing, `MachineSpec` registration, `--no-default-features` `#![no_std]` compilation, and `0` compiler warnings.

## Wave 5 (T19–T24 — Electro Percussion, West Coast LPG, ByteBus R-2R, Transwave & Spatial Bus)

> **Coordination & Sequencing Note**: Wave 4 (`T15`–`T18`) is merged on `main`. [`crates/leviathan-dsp/src/spec.rs`](crates/leviathan-dsp/src/spec.rs) drives lane dropdowns, tracker header badges, macro sliders, `.leviathan.json` slugs, and WAV stem names automatically. **`T19` (`perc.rs`), `T20` (`west.rs`), `T21` (`bbus.rs`), and `T22` (`otis.rs`)** each live in an isolated `#![no_std]` submodule under `crates/leviathan-dsp/src/`, while **`T23` (`bender.rs` + `master.rs` + mixer/master UI)** expands the shared stereo send bus without touching per-voice synthesis files. Strictly uphold `CLEANROOM.md` (`BSD-3-Clause`): implement all DSP from mathematical/behavioral specifications only — never copy or translate `GPL-3.0` VCV Rack / community plugin code or `AGPL-3.0` wrapper modules (`Machinemodule` / `Monomodule`). Keep `core::mem::size_of::<SynthRack>() < 262_144` across all tickets so Windows CI stays well under its 1 MB thread stack.

| Ticket | Slug / Badge | Module | 8-Macro `MachineSpec` (`P0`..`P7`) | `#![no_std]` Budget |
| :--- | :--- | :--- | :--- | :--- |
| **`T19`** | `perc` / `PERC` | `crates/leviathan-dsp/src/perc.rs` | `P0 Decay`, `P1 Mode`, `P2 BodyTune`, `P3 Snappy`, `P4 MetalSpread`, `P5 BandTone`, `P6 Drive`, `P7 PitchEnv` | `<= 128 B` / lane |
| **`T20`** | `west` / `WEST` | `crates/leviathan-dsp/src/west.rs` | `P0 VactrolDecay`, `P1 FoldDrive`, `P2 Symmetry`, `P3 TzfmDepth`, `P4 ModRatio`, `P5 RingMix`, `P6 LpgMode`, `P7 Strike` | `<= 160 B` / lane |
| **`T21`** | `bbus` / `BBUS` | `crates/leviathan-dsp/src/bbus.rs`, `crates/leviathan-dsp/src/dac.rs` | `P0 Decay`, `P1 BusMask`, `P2 FirTilt`, `P3 R2rSkew`, `P4 ClockHold`, `P5 Cutoff`, `P6 SlewGlitch`, `P7 SubBit` | `<= 96 B` / lane |
| **`T22`** | `otis` / `OTIS` | `crates/leviathan-dsp/src/otis.rs` | `P0 Decay`, `P1 TableSel`, `P2 FramePos`, `P3 ScanDepth`, `P4 K1Cutoff`, `P5 K2Reso`, `P6 FixedGrit`, `P7 LoopMode` | `<= 128 B` / lane (+ static ROM) |
| **`T23`** | *(Bus FX)* | `crates/leviathan-dsp/src/bender.rs` | Shared `SpoonBenderBus`: `ShiftHz`, `Feedback`, `TankDecay`, `Freeze` + per-lane `fx_send` | `<= 64 KiB` shared on `MasterBus` |
| **`T24`** | `otis2` / `OT2` | `crates/leviathan-dsp/src/otis_twin.rs` | `P0 Decay`, `P1 TableSel`, `P2 FramePos`, `P3 ScanDepth`, `P4 FilterF1`, `P5 FilterF2`, `P6 TwinSpread`, `P7 ModeGrit` | `<= 96 B` / lane (+ shared ROM) |

### `T19` – Clean-Room `ElectroPerc` Drum & 6-Oscillator Metallic Percussion Voice (`PERC`)
  - **Status**: `IMPLEMENTED` (`c125d5b`). Select `PERC` in Lane Patch or Step Lock for snare, clap, rimshot, and metallic hat modes.
  - **Owned Files**: new `crates/leviathan-dsp/src/perc.rs`, plus enum/table registration in `crates/leviathan-dsp/src/spec.rs` & `crates/leviathan-dsp/src/lib.rs`
  - **Goal**: Add `MachineKind::ElectroPerc` (`slug: "perc"`, `badge: "PERC"`), a dedicated `#![no_std]` analog/electro percussion synthesizer covering snappy snares, multi-tap claps, rimshots, and 6-ratio metallic hi-hats/cymbals without requiring external `.wav` samples.
  - **Scope & Constraints**:
    - Implement four continuous or stepped percussion topologies selected via `P1 Mode`: (0) dual-bridged-T / pitch-swept snare membrane + filtered noise snare wires, (1) 4-burst micro-envelope handclap (`~10 ms` retrigger bursts into resonant bandpass tail), (2) high-Q dual-oscillator rimshot/clave transient, and (3) 6-square-oscillator inharmonic ring/XOR cymbal-hat matrix routed through a steep highpass/bandpass SVF.
    - Register 8 `MachineSpec` macros (`0.0..=1.0`): `P0 Decay` (`0.32`), `P1 Mode` (`0.10`), `P2 BodyTune` (`0.45`), `P3 Snappy` (`0.55`), `P4 MetalSpread` (`0.50`), `P5 BandTone` (`0.58`), `P6 Drive` (`0.30`), `P7 PitchEnv` (`0.40`).
    - Zero heap allocations, zero external crates, and `<= 128` bytes per-voice state; retrigger cleanly on `T11` `retrig` ratchets (`1..=4`).
  - **Acceptance Criteria**:
