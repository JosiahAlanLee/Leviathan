# Clean-Room Specification & Provenance Boundary

Leviathan is licensed under `BSD-3-Clause`. This document gives the clean-room rules and records permitted source adaptations.

1. **Permitted Inputs**
   - Score v3 structure, `1/4x`–`8x` pattern timing, `lowbias32` (`0x7feb352d` / `0x846ca68b`, salt `0x70726f62`), and `FILL` semantics as documented in `JosiahAlanLee/Gorgon/spec/`.
   - Control Voltage equations (`1V/oct` pitch with `pitch_zero = 60` or `48`, `Clock`, `Reset`, `Run`, `Gate`, `Velocity`, `5V`/`10V` automation, and `-5V..+5V` bipolar `roll`).
   - 9-channel `0V`/`10V` `ByteBus` word/clock encoding and the `336`-byte `GORGSND1` (`VERSION = 2`) shared-memory packet layout.
   - The ES5505 datasheet and the two BSD-3-Clause MAME files named in section 7 are permitted for the ES5505 chip core. Those two files are the only permitted MAME inputs.
   - The Yamaha YM2151/YM3012 documentation and the five pinned BSD-3-Clause ymfm files in section 8 are permitted for the OPM/OPP core.
   - Yamaha TX81Z documentation and pinned BSD-3-Clause ymfm OPZ files in section 9 are permitted for the YM2414 core.
   - VST3 interface definitions are used through the `vst3 = "0.3"` raw bindings from [`coupler-rs/vst3-rs`](https://github.com/coupler-rs/vst3-rs/tree/b2a45f2d40e602eff5a224b41613735388868590), dual-licensed MIT/Apache-2.0. Leviathan's host, COM owner/stage split and stereo test effect are original Rust implementations; no VST SDK source is vendored.

2. **Excluded Source Material:**
   - Zero source files, functions, or expressions are copied or translated from `AGPL-3.0-or-later` (`hydrapy`) or `GPL-3.0` (`VCV Rack` / `vcv/adapter`) repositories.
   - `rack/` is an original module written against VCV Rack's public plugin API. It is built separately with the Rack SDK, is not part of the Cargo workspace, and contains no code from Rack, `vcv/adapter` or GorgonBridge. `rack/src/sound-link.hpp` is Gorgon's BSD-3-Clause `spec/sound-link.hpp`, unchanged. Jack names and the BUS IN layout follow Gorgon's specification.
   - The tracker synthesis voices (`leviathan-dsp`), shader sources (`leviathan-gpu`), and native UI/audio shells (`leviathan-app`) are original clean-room implementations.
   - `RustAudio/vst3-sys` is rejected because its GPLv3 license is incompatible with this repository's clean-room boundary. The evaluated `vst3-host` crates are not dependencies or source bases for this implementation; their mutex-based processing and unresolved archived dependency did not meet Leviathan's real-time and build requirements.

3. **Wave 5 DSP Provenance**
   - PERC and WEST use the roadmap's behavioral descriptions, original oscillator and envelope equations, and Leviathan's existing DSP primitives. OTIS generates its own single-cycle tables from Fourier coefficients at compile time.
   - BEND uses the published [allpass quadrature topology](https://www.mikrocontroller.net/attachment/33904/hilbert_Olli_Niemitalo.pdf) with independently fitted coefficients and a [normalized orthogonal feedback network](https://www.di.univr.it/documenti/ArticoloRivista/allegato/allegato574545.pdf). The source inputs for Wave 5 were the roadmap, mathematical descriptions, and Leviathan's existing Rust code.
   - BBUS uses the [Parallel Sum behavior](https://github.com/JosiahAlanLee/DSP_Emulation/blob/a369a4a16898068be769622231241722dc674e0f/docs/NLC_BUS_SPEC.md#5-parallel-sum-from-burhans-timbre) and the [Adapter clock contract](https://github.com/JosiahAlanLee/DSP_Emulation/blob/a369a4a16898068be769622231241722dc674e0f/vcv/bytebus/docs/ADAPTER.md#clocks-startup-and-reset). The tracker bridge, register injection, FIR morph, and ladder transfer and transient are original Rust derived from those behaviors and the T21 requirements.
   - OTIS Twin uses the supplied T24 Rust prototype, the behavioral references in the roadmap, and Leviathan's DSP primitives. It generates its shared 16 KiB tables from mathematical waveforms.

4. **Wave 6 DSP Provenance**
   - T25 uses the supplied Rust prototype and the converter behavior described in the roadmap. Yamaha's datasheet supplies the YM3012 serial fields. The CZ transfer is a provisional mathematical model.
   - T26 uses the supplied FS77 Rust prototype, Yamaha's SY77 and FS1R behavioral descriptions, and Leviathan DSP primitives. The waveform modulator reads Leviathan's generated OTIS table.
   - T27 uses the supplied K26 Rust prototype, the Kurzweil behavioral references in the roadmap, and Leviathan DSP primitives. The three-stage routing, oscillator and filter voicing, and recursive modulation are Leviathan's implementation. The keymap source reads Leviathan's generated OTIS tables.

5. **Wave 7 DSP Provenance**
   - T28–T30 use the capture, frame scanning, and audio input behavior linked in the roadmap. They reuse Leviathan's clock, mixer, OTIS voices, and VAST algorithms with a new project sample source.
   - T31 uses the clock and reset contract in the [ByteBus Register manual](https://github.com/JosiahAlanLee/DSP_Emulation/blob/a369a4a16898068be769622231241722dc674e0f/vcv/bytebus/docs/MANUAL.md) and the identity and inversion anchors in the [Lookup manual](https://github.com/JosiahAlanLee/DSP_Emulation/blob/a369a4a16898068be769622231241722dc674e0f/vcv/bytebus/docs/LOOKUP.md). The tracker routing and maps are original Rust. Carbon's standalone draft informed the scope review.

6. **Wave 8 DSP Provenance**
   - Echo and ESP use the behavior linked in the roadmap. The delay, sample-rate converter and number policy are original Rust. They reuse Leviathan's quadrature shifter and Space tank. The ESP rates and echo memory limit model the documented constraints.
   - OtisKit uses the published one-shot, slot addressing and pitch-rate behaviors, with Leviathan's own tracker note map. The factory kit is generated from original sine and noise envelopes. REWORK uses the documented grain scatter and seam behaviors with a shared grain schedule for stereo.

7. **Register-Level ES5505 ("OTIS") Core (`crates/leviathan-dsp/src/es5505.rs`)**
   - The ES5505 chip core is a Rust adaptation of MAME's [`src/devices/sound/es5506.cpp`](https://github.com/mamedev/mame/blob/20d278a27f121c8ef0ca561622267775fa9cab9d/src/devices/sound/es5506.cpp) and [`src/devices/sound/es5506.h`](https://github.com/mamedev/mame/blob/20d278a27f121c8ef0ca561622267775fa9cab9d/src/devices/sound/es5506.h) (BSD-3-Clause, copyright Aaron Giles), informed by the [Ensoniq ES5505 hardware datasheet](https://www.dosdays.co.uk/media/ensoniq/es5505%20-%20OTIS.pdf). The adapted source retains the upstream copyright notice and full license.
   - `ActResampler` reuses Leviathan's polyphase windowed-sinc kernels from `otis_kit.rs`, now shared through `polyphase.rs`, and the DC blocker from `esp.rs`. The module includes no Ensoniq OS, TransWave, or ESP ROM binaries.

8. **Register-level YM2151 / YM2164 (OPM / OPP)** (`crates/leviathan-dsp/src/ym2151.rs`)
   - Rust adaptation of Aaron Giles's [ymfm at 81aec25ccbb98f4873a255f7551ac4dadac59b4a](https://github.com/aaronsgiles/ymfm/tree/81aec25ccbb98f4873a255f7551ac4dadac59b4a), `src/ymfm.h`, `src/ymfm_fm.h`, `src/ymfm_fm.ipp`, `src/ymfm_opm.h`, `src/ymfm_opm.cpp` (BSD-3-Clause, copyright 2021 Aaron Giles). The source retains the upstream notice and license. The phase-step table is from David Viens's analysis as reproduced by ymfm with permission.
   - The converter reuses `dac.rs`; resampling reuses `polyphase.rs`. No instrument ROMs are included. Source/table comparison is not proof of differential sample parity. Hardware measurements and executable reference comparisons remain necessary.

9. **Register-level YM2414 (OPZ)** (`crates/leviathan-dsp/src/ym2414.rs`)
   - Rust adaptation of Aaron Giles's [ymfm at 81aec25ccbb98f4873a255f7551ac4dadac59b4a](https://github.com/aaronsgiles/ymfm/tree/81aec25ccbb98f4873a255f7551ac4dadac59b4a), `src/ymfm.h`, `src/ymfm_fm.h`, `src/ymfm_fm.ipp`, `src/ymfm_opz.h`, `src/ymfm_opz.cpp` (BSD-3-Clause). Retains upstream notice and license; phase table credited to David Viens's analysis as reproduced by ymfm with permission.
   - Eight submitted original patches, no factory ROM dumps. Fixed-frequency nominal-Hz arithmetic is deliberately corrected from the pinned reference, with explicit reference mode for differential tests. Waveform and analog behavior remain unmeasured; source correspondence is not executable parity.

## ESQ-1-inspired hybrid engine (`crates/leviathan-dsp/src/esq1.rs`)

The submitted `leviathan-esq1-starter-bundle.zip` contains a Rust implementation
marked `BSD-3-Clause` and states that it was authored from public Ensoniq ES5503,
Curtis CEM3378/3379 and ESQ-1 musician documentation. Integration retains that
license, repairs the engine and adds original Leviathan tracker, patch graph,
editor, persistence and control wiring. The 32 signed-byte waveform tables are
generated from mathematical functions in the source; no proprietary Ensoniq ROM
or factory patch dump is included. No GPL/AGPL emulator source was consulted or
adapted for this integration.

The public [Ensoniq ES5503 DOC Engineering Reference Specification](https://www.brutaldeluxe.fr/documentation/cortland/v4_13_EnsoniqDOC.pdf)
was reviewed as a behavioral reference. The implementation is a compact inspired
model, not a full ES5503 register emulator. The supplied CEM/manual reference
links could not be retrieved during this integration; their presence in the
starter does not constitute independent verification of its analog model.
Source review and regression tests do not establish hardware, waveform, clock,
filter or factory-preset parity. See [ESQ-1 behavior and limits](docs/ESQ1.md).

## Kurzweil K2000-inspired V.A.S.T. (`crates/leviathan-dsp/src/k2000.rs`)

The submitted BSD-3-Clause implementation states that it was derived from published K2000 musician's/reference documentation, without firmware, microcode or WaveROM dumps. Retain its copyright and use only public behavioral documentation for further implementation, including [Kurzweil's K2000 support and V.A.S.T. overview](https://kurzweil.com/k2000/). Existing Leviathan generated OTIS tables and user PCM are permitted inputs. This source review does not establish hardware, algorithm-table or sample parity. No Rack/AGPL adapter code is imported.

## Modular Patch Studio, Séance & ByteBusLab Suite (`seance.rs`, `bytebus_lab.rs`, `patchbay.rs`)

- `crates/leviathan-dsp/src/seance.rs` is a submitted `#![no_std]` Rust implementation stated to be derived from the `BSD-3-Clause` behavioral specifications in `JosiahAlanLee/DSP_Emulation/vcv/seance/docs/{MANUAL,BYTE_BUS}.md` and published phase-vocoder literature (Flanagan & Golden; Laroche & Dolson).
- `crates/leviathan-dsp/src/bytebus_lab.rs` and `crates/leviathan-dsp/src/patchbay.rs` are submitted `#![no_std]` Rust implementations stated to be derived from the `BSD-3-Clause` behavioral specifications in `JosiahAlanLee/DSP_Emulation/docs/{BYTE_BUS_SPEC,NLC_BUS_SPEC,DAC_STAGE_SPEC}.md`, `vcv/bytebus/docs/*.md`, `vcv/otislab/docs/CAPTURE.md`, and `vcv/pvx/README.md`, plus Ramanujan's published 1913 continued-fraction recurrence.
- The submission states that no source code is copied or translated from `AGPL-3.0` (`hydrapy`, `machinemodule`, `monomodule`, `vcv/adapter`) or `GPL-3.0` (`VCV Rack` SDK). Hardware parity has not been established.

## Bessel-inspired membrane and Beater transient percussion

The supplied `apply_leviathan_bessel_beater_percussion.py` contains BSD-3-Clause
Rust implementations for `bessel_membrane.rs` and `beater_impulse.rs`. The
submission states that it uses mathematical descriptions and original synthesis
code, without proprietary, GPL or AGPL source inputs. This review ports those
submitted Rust modules to the current tracker/graph architecture and corrects
state lifecycle, sample-rate scaling, validation and UI behavior; no Rack source
code is imported.

The membrane is a modal synthesis approximation using selected circular-membrane
Bessel roots, authored mode weights, heuristic tension/cavity controls, a snare
noise path and a delayed shell feedback network. It is not a complete wave-equation
solver or a calibrated acoustic model. Its two full-model outputs are authored
center/rim pickup mixtures, not measurements of a physical instrument. Bounded
and decaying regression outputs are not a proof of passivity for every possible
control signal.

The Beater uses six deterministic phase-reset transient formulas and two body
resonators. Presets are authored synthesis settings. No hardware, acoustic or
external plug-in parity is asserted for either engine. See
[the percussion review](docs/PERCUSSION_REVIEW.md) for the concrete behavior,
corrections and verification scope.

## AnalogDrum and DigitalWave voices

`crates/leviathan-dsp/src/analog_drum.rs` and
`crates/leviathan-dsp/src/digital_wave.rs` are original clean-room voices added
as compact machines 18 and 19. Each is assembled from first principles only:
`AnalogDrum` from a pitch-swept two-shape oscillator, a noise membrane, a
transient click and a saturating output stage; `DigitalWave` from two
phase-distorted oscillators with selectable waveform, bit-depth reduction,
sample-hold, a lowpass and a saturating output stage.

No code, tables or samples are copied or translated from the Machinemodule or
Monomodule Rack plugins, the dsp56300 / Machinemodule / Monomodule emulator
cores, HydraPy, VCV Rack, or any Elektron firmware. These voices use
Leviathan's own compact machine IDs and original names; no Elektron product or
machine names appear in the code, UI or saved projects. They are not parity
models of any specific instrument, and no hardware comparison has established
sample parity.

## Optical Visual-to-Audio Reader (`optical_reader.rs`, `optical.rs`)

`crates/leviathan-dsp/src/optical_reader.rs` and `crates/leviathan-gpu/src/optical.rs`
are original BSD-3-Clause clean-room implementations assembled strictly from first
principles:

- Variable-density optical slit scanning reads Rec.709 luminance vertically along
  stereo left/right columns with DC removal and a raised-cosine boundary taper.
- Iso-luminance contour X/Y tracing detects horizontal and vertical threshold
  crossings on a 64×36 strided luminance grid, orders crossings via a greedy
  nearest-neighbor walk, and resamples uniformly to a 128-sample stereo beam.
- The `#![no_std]` real-time scanner crossfades incoming 60 Hz visual tables with
  DC blocking, two-pole lowpass optical-cell smoothing, and soft saturation.

Zero source code, expressions, or algorithms were copied or translated from
`hydrapy` (AGPL-3.0) or `VCV Rack` (GPL-3.0).

## FmPercussion and Ensemble voices

`crates/leviathan-dsp/src/fm_perc.rs` and
`crates/leviathan-dsp/src/ensemble.rs` are original clean-room voices added as
compact machines 20 and 21. `FmPercussion` is assembled from a two-operator
phase-modulation drum with separate carrier-pitch and modulation-index
envelopes, a noise click and a saturating output stage. `Ensemble` is assembled
from three detuned oscillators whose spread is swept by a slow chorus LFO, a
selectable waveform, a lowpass and a saturating output stage.

No code, tables or samples are copied or translated from the Machinemodule or
Monomodule Rack plugins, the dsp56300 / Machinemodule / Monomodule emulator
cores, HydraPy, VCV Rack, or any Elektron firmware. These voices use Leviathan's
own compact machine IDs and original names; no Elektron product or machine names
appear in the code, UI or saved projects. They are not parity models of any
specific instrument, and no hardware comparison has established sample parity.

## Bass voice and lane insert effects

`crates/leviathan-dsp/src/bass.rs` (compact machine 22) and
`crates/leviathan-dsp/src/lane_fx.rs` (per-lane chorus, phaser and ring-mod
inserts) are original clean-room implementations. The bass is a selectable
waveform oscillator with a detuned twin and sub octave through a resonant,
envelope-swept lowpass and a saturating output stage. The inserts are a short
modulated-delay chorus, a four-stage one-pole-allpass phaser, and an oscillator
ring mod.

No code, tables or samples are copied or translated from the Machinemodule or
Monomodule Rack plugins, the dsp56300 / Machinemodule / Monomodule emulator
cores, HydraPy, VCV Rack, or any Elektron firmware. These voices use Leviathan's
own compact machine IDs and original names; no Elektron product or machine names
appear in the code, UI or saved projects. They are not parity models of any
specific instrument, and no hardware comparison has established sample parity.

## SID voice

`crates/leviathan-dsp/src/sid.rs` (compact machine 23) is an original clean-room
single-channel SID-style voice: a 24-bit phase accumulator drives a 12-bit
triangle/saw/pulse generator and the documented 23-bit noise LFSR, with ring
modulation against a fixed 2:1 source, an attack/decay/sustain/release envelope
and a multimode filter. It is written from the MOS 6581/8580 chip's documented
behavior and public knowledge; no code is copied or translated from reSID or any
other GPL or emulator source, and the combined-waveform bits are approximated
with blends rather than the chip's analog DAC table. It is a behavioral model,
not an analog-accurate emulation, and no sample parity with the chip has been
established.

## Author-requested Leviathan Droid ports

The Droid modules adapt the author's
[`Leviathan_Droid/app/src/main/cpp`](https://github.com/JosiahAlanLee/Leviathan_Droid/tree/455a9a300db925c5640ad34080f2a59b0a8a6970/app/src/main/cpp)
at commit `455a9a300db925c5640ad34080f2a59b0a8a6970`, at the author's explicit
request. They retain Josiah Alan Lee's copyright and this repository's
BSD-3-Clause license. Droid carries the same author's BSD notice in
`app/src/main/assets/Leviathan-LICENSE.txt`; it has no separate root license.
This entry records the authorized source adaptation precisely, rather than
asserting an independently verified license for every file in the Droid repo.

| Rust implementation under `crates/leviathan-dsp/src` | Authorized source boundary |
| --- | --- |
| `droid.rs` | `synth.hpp` engines 0–3: folded phase, FM, inharmonic and phase feedback, including phase/envelope timing |
| `droid_coupled.rs` | `coupling.hpp::Lattice`: three complex resonators and the coupled secondary oscillator; this does not port Droid's cross-part coupling matrix |
| `droid_spectrum.rs` | `neural.hpp`, `neural_weights.hpp` and `recurrent.hpp`: the spectral decoder, spectrum interpolation, harmonic reader, recurrent clock and pinned factory weights |
| `droid_graph.rs` | `program.hpp::GraphState` and the corresponding `synth.hpp` dynamic-source path: shapers, DC removal, state-variable filter, shared control/spectrum timing and per-voice envelope/order |
| `droid_memory.rs` | `memory.hpp::AudioMemory`, `Grain` and `GranularVoice`: rolling capture, valid-history addressing, two-grain playback, windows and jitter |
| `droid_imprint.rs` | `memory.hpp::ImprintAnalyzer` and `ImprintState`: analysis kernels, harmonic tilt, normalization, interpolation and harmonic reader |
| `droid_math.rs` | Local mathematical polynomial evaluation for sine, exponential, power of two and hyperbolic tangent; no platform libm source is copied |

The 352 spectral-decoder weights and 36 recurrent-control weights are the
author's literal factory arrays from the pinned headers. The Rust port does
not load external/custom models. It also does not implement Droid's
ROM/Twin compatibility or complete performance
file and route-matrix format. Those sources are not silently mapped to other
Leviathan engines.

No external emulator or GPL/AGPL implementation is used. The stage 1 source
observer in `tools/generate_droid_reference.py` verifies oscillator formulas,
phase updates and envelopes. Stage 2 adds four independent reference tools:

- `tools/droid_coupled_reference.py` calls the actual `Lattice` methods and
  records state, including signed phase movement and long unexcited tails.
- `tools/generate_droid_spectrum_reference.py` calls the original decoder,
  harmonic reader and recurrent state and records the factory arrays.
- `tools/generate_droid_graph_reference.py` calls the unmodified `GraphState`
  for every shaper/filter pair and records its state.
- `tools/generate_droid_dynamic_reference.py` observes the original source,
  graph and voice stages in `synth.hpp`. Before recording the 48 full voice
  trajectories, it verifies bit-identical public-event stereo traces between
  the unmodified and instrumented C++ builds.
- `tools/generate_droid_memory_reference.py` calls the original rolling
  memory and granular voice across capture, direction and generation changes.
- `tools/generate_droid_imprint_reference.py` calls the original analysis
  kernels and imprint state and records their continuous interpolation.
- `tools/generate_droid_memory_graph_reference.py` observes complete source
  7/8 voices with continuous capture in `synth.hpp`, after verifying identical
  public-event output from unmodified and instrumented builds.

These tools check the source commit/hashes before compiling and generate the
checked-in Rust test fixtures under `crates/leviathan-dsp/tests/fixtures`.
They observe the original equations rather than transcribing an oracle.
C++ is needed only to regenerate reference data, not to build or run Leviathan.

The host gain, stored-control initialization, note allocation, bounded
retrigger crossfade, capture routing/gain, note seeding and tiny-state handling differences are documented in
[Droid synth ports](docs/DROID_PORTS.md), together with the measured comparison
scope and regeneration commands. The resonator retains its original
per-sample damping. Full Droid stereo-master parity, universal nonlinear
waveform parity and listening comparisons are not asserted. Stage 1's
historical validation is recorded separately from the integrated stage 2
and stage 3 validation status.

## CZ-5000 bundle adaptation

`cz5000.rs` and `mn3209_chorus.rs` are adapted from the user-supplied
`leviathan-cz5000-mn3209-bundle.zip`, marked BSD-3-Clause. The integration replaces
the bundle's simplified standalone oscillator/ADSR fallback with Leviathan's
existing `upd933.rs` and `cz_env.rs`; it introduces no additional MAME or other
third-party emulator implementation. Shared-chip register ownership, IRQ routing,
headroom, tracker overlays, state lifecycle and tests are original integration work.

Casio's CZ-5000 service manual (June 1985, sections 20–20.4 and MA2M parts list)
and Panasonic's MN3209 datasheet are documentation inputs. The supplied dual-BBD
quadrature hardware account is contradicted by the service manual's three BBDs
and paired three-phase LFOs. The software effect is therefore described as an
authored fractional-delay, MN3209-inspired chorus. It does not claim the original
charge-transfer, compander, circuit or factory-preset behavior. Sources, musical
interfaces and further limitations are recorded in [CZ-5000 adaptation](docs/CZ5000.md).

## Disorder Resonator

`crates/leviathan-dsp/src/disorder_resonator.rs` is an original BSD-3-Clause
implementation of a finite Hermitian resonator network, using normalized complex
plane rotations, a symmetric split step, uniform damping, spatial excitation
and pickups. It reuses Leviathan's existing `lowbias32` helper. No implementation,
proof artifact, dataset or generated coefficient table was imported from
`openai/math`.

The mathematical research review used
[`openai/math` at `231fff3d84657fd4e36282e32c099d048bbe6b68`](https://github.com/openai/math/tree/231fff3d84657fd4e36282e32c099d048bbe6b68),
whose repository license is Apache-2.0. Family 261 supplied the background
question about localization and propagation, through
[Pure-Point Spectrum for the Two-Dimensional Anderson Model at Every Positive Disorder](https://github.com/openai/math/blob/231fff3d84657fd4e36282e32c099d048bbe6b68/preprints/Pure-Point-Spectrum-for-the-Two-Dimensional-Anderson-Model-at-Every-Positive-Disorder-September-23-2026/paper.pdf)
and
[Absolutely Continuous Spectrum for Weak-Disorder Anderson Models in Dimensions at Least Three](https://github.com/openai/math/blob/231fff3d84657fd4e36282e32c099d048bbe6b68/preprints/Absolutely-Continuous-Spectrum-for-Weak-Disorder-Anderson-Models-in-Dimensions-at-Least-Three-September-23-2026/paper.pdf).
The collection's [README](https://github.com/openai/math/blob/231fff3d84657fd4e36282e32c099d048bbe6b68/README.md)
describes it as raw research with differing verification status.

Those manuscripts concern infinite random lattices. The implemented instrument
has 32 sites, a fixed pseudorandom detuning field and discrete modes at every
setting; its stability follows directly from its finite rotation and damping
construction. This implementation neither reproduces the manuscripts' new
theorems nor claims a novel synthesis principle. Its numerical, stereo and
control contracts are documented in [Disorder Resonator](docs/DISORDER_RESONATOR.md).

## Light bus and material sources (`light.rs`, `light.wgsl`, `materials.wgsl`)

The Light solver is an original Rust and WGSL implementation of reciprocal holographic
radiance cascades, published by [Orion Reed](https://orionreed.github.io/radiance/reciprocal-hrc/)
after Freeman, Sannikov and Margel ([arXiv:2505.02041](https://arxiv.org/abs/2505.02041)).
It was written from the mathematical derivation in
[`rhrc-ts/docs/algorithm.md`](https://github.com/donpark/rhrc-ts/blob/main/docs/algorithm.md)
(MIT, Copyright (c) 2026 rhrc-ts contributors), including its two tuned chord lengths.
None of that project's source files were read or copied.

HydraPy has features of the same kind. Its user guide and example pictures were read for
what they do. No HydraPy source file was opened, copied or translated.

## Veins (`veins.rs`, `veins.wgsl`)

An original implementation of first-passage growth: Dijkstra's shortest paths over a
jittered grid with Gamma-distributed costs, and vein widths from Murray's law. HydraPy's
user guide names the same well-known methods and was read for what its version does. No
HydraPy source file was opened, copied or translated.

## Colonies (`colony.rs`, `colony/life.rs`, `colony_cells.wgsl`, `colony_flat.wgsl`, `colony_solid.wgsl`)

An original simulation: discs pressed apart, each following a small decision tree, drawn
as a power diagram. HydraPy's user guide and example pictures were read for what its
colonies do, and the three worlds and their vocabulary follow that description. The rules,
rates and drawing are Leviathan's own. No HydraPy source file was opened, copied or
translated.

## Parametron ring (`parametron.rs`)

An original behavioural model written from the published principle of the parametron: a
saturating tuned circuit pumped at twice its frequency (E. Goto, *Proc. IRE* 47(8), 1959).
The starting point was the owner's design notes. No code, schematic or simulator source
was copied or translated.

## Shield (`shield.rs`, `shield.wgsl`)

Original code written from the public procedure for casting a geomantic shield chart, as
described in [Geomancy Step-by-Step](https://www.princeton.edu/~ezb/geomancy/geostep). The
rhythm, pitch and clock rules and the picture are Leviathan's own. No code was copied.

## Iron pond (`pond.rs`, `pond/tank.rs`, `pond.wgsl`)

An original simulation suggested by published accounts of Stafford Beer's 1962 tank of
iron-fed plankton and Gordon Pask's 1958 iron threads. The rules, rates and drawing are
Leviathan's own. No code was copied or translated.
