# Leviathan Droid synth ports

This series brings the author's C++ Droid instruments into the Rust tracker.
The source reference is
[`Leviathan_Droid` at `455a9a3`](https://github.com/JosiahAlanLee/Leviathan_Droid/tree/455a9a300db925c5640ad34080f2a59b0a8a6970).
Stage 1 adds four classic lane instruments. Stage 2 adds four dynamic sources
as lane instruments and a reusable Patch Studio graph synth. Stage 3 adds
Granular memory, Spectral imprint and shared live capture banks. The existing
Rust instruments keep their own implementations and rendering.

## Stage 1: four classic voices

Choose an instrument in **Lane Patch**, then edit its eight macros. The same
parameters support per-step SoundLocks, named lane-macro controls and morphs.
Step machine locks can switch between these voices and existing instruments.
Project saving retains the machine slug, macro values and numeric step locks;
WAV export uses the same rack implementation and names stems with the slug.

Heavy/Pure Data export supports these four classic voices. Each playing Droid
lane uses one machine and has release spillover off. The
[Droid Heavy export guide](DROID_HEAVY_EXPORT.md) lists the verified render
scope and host requirements.

| Instrument | Badge / stable ID | Saved slug | P0 | P1 |
| --- | --- | --- | --- | --- |
| Droid Folded Phase | DFLD / 24 | `droid_fold` | Phase-warp knee, 0.12–0.88 of a cycle | Outer sine-fold angle, 1.57–6.57 radians |
| Droid FM | DFM2 / 25 | `droid_fm` | Phase-modulation index, 0.1–7.1 radians | Modulator ratio, 1–6 times the note |
| Droid Inharmonic | DINH / 26 | `droid_inharm` | Second partial ratio, 2.01–3.51 | Third partial ratio, 3.79–5.79 |
| Droid Phase Feedback | DPFB / 27 | `droid_feedback` | Previous raw sample into phase, 0–3 radians | Modulator ratio 0.5–3.5 and depth 0–1.5 radians |

P0/P1 correspond to Droid's resolved X/Y controls, after its Alpha/Beta macro
routing. Their defaults are `32/127` and `45/127`. The Inharmonic voice retains
the source's fundamental/partial weights of 0.57, 0.28 and 0.15. Phase Feedback
feeds back the previous **raw oscillator** sample, before envelope and mixing.

The other six macros are common to all four voices:

| Slot | Control | Mapping from normalized value p | Default |
| --- | --- | --- | --- |
| P2 | Attack | `1 + 300*p*p` milliseconds | 0.1 → 4 ms |
| P3 | Release | `5 + 2000*p*p` milliseconds | 0.2 → 85 ms |
| P4 | Pitch Bend | `4*p - 2` semitones | 0.5 → zero |
| P5 | Phase Mod | `180*p - 90` degrees | 0.5 → zero |
| P6 | Amp Mod | `0.5 + p` amplitude multiplier | 0.5 → unity |
| P7 | Level | Linear voice level, 0–1 | 0.7 |

Attack and release are exponential time constants, not times to reach exact
full scale or silence. With the default release, the internal envelope is
retired below 0.0001. Macro tooltips show the corresponding physical values.

### Stage 1 behavior and host differences

The oscillator equations, f32 phase accumulation, first-sample phase advance,
continuous modulation ratios, amplitude weights and increment caps come from
the original `synth.hpp`. The fundamental is capped at 0.20 cycles per sample;
FM and second-partial increments at 0.35; the third additive partial at 0.40.
These caps can change high-note ratios, exactly as in Droid. These voices are
not newly oversampled, so strong nonlinear modulation can alias.

P0/P1 retain a 12 ms exponential slew. A newly assigned Rust lane starts at its
stored patch values. Droid instead continuously slews the part controls while
it is silent. Subsequent Rust parameter changes slew across ordinary notes,
held-gate retriggers and release-spillover note replacement. Other macros apply
at the tracker/control event boundary without that X/Y slew.

The Rust host owns note allocation. Each lane has its own oscillator state;
existing optional release spillover can retain an older note. Droid allocates
eight voices per part. This stage does not import its four-part performance
files, Alpha/Beta route matrix, MIDI channel mapping or cross-part coupling.
The existing tracker controls provide direct access to the exposed synthesis
parameters.

Two numerical robustness corrections are deliberate:

- Retriggering an occupied monophonic voice uses a bounded crossfade with a 3 ms
  exponential time constant from
  its previous sample. Droid adds a decaying previous sample to the new attack;
  repeated fast triggers with changing phase can accumulate that residual.
  The Rust crossfade remains within the voice's amplitude range even for a
  trigger every one or two samples. Spillover uses the separately retained
  old note instead of this local crossfade.
- Inaudibly small X/Y differences and crossfade weights are flushed before
  entering the subnormal range. The original exponential curves are retained
  above `1e-20`.

**Gain and stereo:** these voices return normalized mono audio multiplied by
their envelope, velocity, Level and Amp Mod. Droid's fixed 0.10 part-mix trim
and its `0.8*tanh` stereo master are not copied into the voice. Leviathan's
existing lane gain, pan, inserts, sends and master limiter handle the signal.
Consequently a full Droid stereo render is not a sample-parity reference for
the Rust mix. This change adds no pan offsets and changes no existing mix or
stereo-width settings.

### Stage 1 reference verification

`tools/generate_droid_reference.py` compiles the pinned C++ implementation with
a temporary observer inserted immediately after its existing oscillator
switch. The oscillator equations are not transcribed into the reference
generator. A test-only setter holds X/Y fixed to isolate the synthesis from
the surrounding macro slew.

The generator first compares an unmodified and an instrumented Droid build:
twelve complete stereo traces, covering four engines at 44.1, 48 and 96 kHz,
with note-on, bend, macro edits and note-off, must be exactly equal. It then
records 32 oscillator cases of 32 samples each, including parameter endpoints,
MIDI notes 0 and 127 and the oscillator increment caps. The checked-in binary
fixture includes raw output, envelope, fundamental/modulator/third-partial
phases and raw feedback state.

The Rust tests check:

- Exact phase accumulation against those C++ observations.
- The full short traces for feedforward voices and low-feedback cases, plus
  default envelope/output agreement.
- An eight-sample continuous prefix for feedback-sensitive settings, and every
  individual feedback update evaluated using the observed previous C++ raw
  sample. Rust oscillator phases continue independently throughout this test.
- Longer finite, bounded and deterministic runs, control extremes, release,
  zero-velocity silence, dense retriggers, reset, independent lanes, masked
  locks, named control overlays, spillover, project roundtrip and stem export.

The local sine helper uses wide intermediates and a degree-17 polynomial,
leaving all existing Rust voice math unchanged. Even a one-ULP sine difference
can grow through nonlinear feedback. These tests establish agreement of the
update equations and the tested short trajectories; they do not claim bit
identity or long waveform parity at high feedback, or a listening comparison.

To regenerate the fixture from a clean checkout at the pinned commit:

```sh
python3 tools/generate_droid_reference.py \
  --source /path/to/Leviathan_Droid \
  --output /tmp/leviathan-droid-reference
cmp /tmp/leviathan-droid-reference/droid_oscillators_reference.bin \
  crates/leviathan-dsp/tests/fixtures/droid_classic_455a9a3.bin
```

The source hash and commit are checked before compilation. The generated JSON
also records every native header's hash, compiler/flags, envelope checkpoints
and the unmodified/instrumented comparison. C++ is only needed to regenerate
reference data; building and running Leviathan remain Rust-only.

#### Historical stage 1 validation

The stage-1 change passed these repository gates on Linux with Rust 1.100.1,
with no compiler warnings:

```sh
cargo check -p leviathan-core --no-default-features
cargo check -p leviathan-dsp --no-default-features
cargo build --workspace --all-targets
cargo test --workspace
```

Workspace result: **1,475 passed, 0 failed, 4 existing ignored tests**. This
includes 16 new Droid-specific tests, together with the existing registry,
voice survey and legacy render regressions. The reference generator reproduced
the checked-in binary byte for byte. The original Droid synth, coupling,
neural and recurrent C++ host test programs also passed before porting.

This is source, host-render and persistence verification. Native desktop GUI
interaction, physical audio latency and listening comparisons were not tested
in this environment. Cross-platform builds are delegated to the repository's
Linux/macOS/Windows CI.

## Stage 2: dynamic sources and the programmable graph

The second stage adds Resonator lattice, Coupled phase, Neural spectrum and
Recurrent spectrum. Each lane instrument and the **Leviathan Droid Graph Synth**
node use the same Rust source, shaper, DC blocker, state-variable filter and
envelope implementation. The implementation is split between
`droid_coupled.rs`, `droid_spectrum.rs`, `droid_graph.rs` and `droid_math.rs` in
`crates/leviathan-dsp/src`.

### Tracker instruments and macros

Choose one of these instruments in **Lane Patch**. Their eight macros support
per-step SoundLocks, named lane controls and morphs. Machine locks, project
saving, native WAV export and stem names retain the registered IDs and slugs.

| Instrument | Badge / stable ID | Saved slug | P6 | P7 |
| --- | --- | --- | --- | --- |
| Droid Resonator Lattice | DRES / 28 | `droid_resonator` | Attack, default 0.1 | Release, default 0.2 |
| Droid Coupled Phase | DCPH / 29 | `droid_coupled` | Attack, default 0.1 | Release, default 0.2 |
| Droid Neural Spectrum | DNEU / 30 | `droid_neural` | Neural mix, default 1 | Release, default 0.2 |
| Droid Recurrent Spectrum | DREC / 31 | `droid_recurrent` | Neural mix, default 1 | Recurrent depth, default `96/127` |

The first six slots are shared by these four instruments. This is a separate
macro layout from the stage 1 voices above.

| Slot | Control | Meaning | Default |
| --- | --- | --- | --- |
| P0 | X | Source control and filter cutoff | `32/127` |
| P1 | Y | Source control where applicable, and shaper drive | `45/127` |
| P2 | Z | Source control and auxiliary oscillator ratio | `64/127` |
| P3 | W | Source control and filter resonance | `64/127` |
| P4 | Shaper | Bypass, Sine fold, Ring or Saturate | 0, Bypass |
| P5 | Filter | Bypass, Low pass, Band pass or High pass | 0, Bypass |

Shaper and Filter select the nearest of normalized values `0`, `1/3`, `2/3`
and `1`. An Attack macro maps to `1 + 300*p*p` milliseconds; Release maps to
`5 + 2000*p*p` milliseconds. These are exponential time constants. Neural
Spectrum keeps a 4 ms attack; Recurrent Spectrum keeps a 4 ms attack and 85 ms
release. All four compact instruments use a voice Level of 0.7, with the lane
mixer supplying the usual level and pan controls. The graph node exposes
Attack, Release and Level independently for every source.

Neural mix crossfades the source's `0.65*sin(phase)` fallback into its learned
harmonic spectrum. Recurrent depth blends the four authored latent controls
toward the recurrent model's controls before spectral decoding; zero depth
retains the authored latent values. Neither setting is a wet/dry control for
the shaper or filter.

### Patch Studio workflow and ports

In Patch Studio, open **+ Synths & Capture → Leviathan Droid Graph**, then choose
one of the four sources. The node inspector exposes Source, Shaper, Filter,
X/Y/Z/W, Level, Attack and Release, plus Neural mix for the two spectral sources
and Recurrent depth for Recurrent. Connect a pitch
source to **V/Oct**, a held gate to **Gate**, and **Audio** to the desired audio
destination. A direct tracker LaneGate connection also carries note retriggers
while its gate remains high.

| Input port | Behavior |
| --- | --- |
| V/Oct | Existing host 1 V/oct pitch convention |
| Gate | Holds the envelope at 2.5 V or higher; falling gate starts release |
| Velocity | 0–10 V maps to 0–1; an unconnected port supplies full velocity |
| X CV, Y CV, Z CV, W CV | Add `CV / 10` to the corresponding knob, then clamp to 0–1 before the common control slew |
| Phase CV | ±5 V shifts the Coupled/Neural/Recurrent read phase by ±0.25 cycles; Resonator remains driven by the raw fundamental phase |
| Amp CV | ±5 V maps to an amplitude multiplier of 0.5–1.5 |
| Reset | Clears the note and its control/spectrum state; a held gate starts a fresh note after reset |

**Audio** is normalized mono duplicated to both channels. **Envelope** is the
voice envelope scaled to 0–10 V. These signals use the existing graph routing
and mixer. A Composition-mode node follows the existing pause/resume policy;
its synthesis state is frozen while the composition is paused.

Graph parameters participate in named controls and morphs through the stable
`0xA00` family. Source, Shaper and Filter round to valid enum entries after
control/morph resolution. These overlays leave the authored node parameters
intact; Trigger and Reset use the existing named action mechanism.

| Control ID | Key | Range / interpretation |
| --- | --- | --- |
| `0xA00` | `droid_graph.source` | 0 Resonator, 1 Coupled phase, 2 Neural, 3 Recurrent; stage 3 appends 4 Granular, 5 Imprint |
| `0xA01`–`0xA04` | `droid_graph.x`, `.y`, `.z`, `.w` | 0–1 each |
| `0xA05` | `droid_graph.shaper` | 0 Bypass, 1 Sine fold, 2 Ring, 3 Saturate |
| `0xA06` | `droid_graph.filter` | 0 Bypass, 1 Low pass, 2 Band pass, 3 High pass |
| `0xA07` | `droid_graph.neural_mix` | 0–1 |
| `0xA08` | `droid_graph.depth` | 0–1; default `96/127` |
| `0xA09` | `droid_graph.attack` | 0.001–0.301 seconds |
| `0xA0A` | `droid_graph.release` | 0.005–2.005 seconds |
| `0xA0B` | `droid_graph.level` | 0–1 |
| `0xA0C` | `droid_graph.memory_bank` | Stage 3: 0–7 selects displayed bank 1–8 |
| `0xA0D` | `droid_graph.reverse` | Stage 3: 0 Forward, 1 Reverse; quantized after score/morph resolution |
| `0xAFF` | `droid_graph.output_gain` | Additional named output gain, 0–2 |

Project serialization retains the source, shaper/filter choices, all node
parameters and stable node identity. Heavy/Pure Data export has no model of
these instruments or this node; its preflight rejects them before emitting a
bundle. Native WAV export uses the Rust implementation.

### Preserved source behavior

**Resonator lattice** is Droid's three damped complex resonators, with ratios
`1`, `1.41421356` and `2.71`. The fundamental wraps excite them with
`0.35 + 0.65*X`; each resonator has the source's excitation weight. Z sets
nearest-neighbor coupling through `0.12*Z`. The update reads the previous real
components as one snapshot and bounds both real and imaginary state to
−1…1. A phase-modulation jump cannot create an excitation: only the raw
fundamental wrap does so. This source is unrelated to the ByteBus Lattice
sequencer.

Its damping remains **per sample**, `0.985 + 0.0148*W`. The decay time in
seconds therefore becomes shorter at higher sample rates, exactly as in
Droid. It is not converted into a sample-rate-independent release time. The
note envelope has its separate, rate-corrected release time constant.

**Coupled phase** starts its secondary oscillator at 0.25 cycles. Z sets its
base ratio to `0.5 + 2*Z`; X sets the local phase interaction and W scales its
influence on the read phase. Negative instantaneous increments are retained
and wrapped in both directions. The resonator/secondary-oscillator state is
per voice and is reset with a new note.

**Neural spectrum** retains the fixed 352-weight, four-input/16-hidden-unit
decoder and its sixteen sine/cosine coefficients for eight harmonics. Its
coefficient normalization preserves the source's nominal 0.85 sum-of-magnitudes
ceiling, including ordinary f32 rounding. Harmonics fade between 0.40 and 0.48 cycles per sample. **Recurrent
spectrum** retains the fixed 36-weight, four-state recurrent control model
before that same decoder. The port uses the pinned factory weights; custom
weight-file loading is not included.

X/Y/Z/W have the source's 12 ms exponential slew. Filter coefficients update
every 16 samples, spectrum targets every 32 samples, and recurrent state uses
a separate 100 Hz elapsed-time clock. The 32-sample spectrum interpolation
advances before the voice reads it on that sample. The recurrent clock is
driven by elapsed seconds from the spectrum clock, so callback sizes do not
change its control rate.

One lane `Part` owns the controls, filter coefficients, spectrum interpolation
and recurrent state. The rack advances it once per sample before both the
current voice and an overlapping release tail read it. Each voice separately
owns phases, resonators, graph-filter state and envelope. A tail also keeps a
snapshot of the latest shared Part; if the primary switches to another
machine, the old tail continues from that last snapshot with its saved
parameters. Ordinary note retirement and same-machine retriggers do not
restart the shared spectrum clocks. Each graph node owns its own Part and
voice.

### Shaper, DC removal and filter

The processing order is **source → shaper → DC removal → state-variable
filter → selected tap → envelope/velocity/level**. The auxiliary sine advances
before source evaluation, with a ratio of `1 + 3*Z` and a 0.45-cycle increment
cap. The fundamental keeps the source's 0.20-cycle cap; each lattice resonator
also caps its ratio-scaled increment at 0.45. These caps can change high-note
ratios. No new oversampling is added, and nonlinear settings can alias.

| Shaper | Source mapping, with input s and auxiliary sine a |
| --- | --- |
| Bypass | `s` |
| Sine fold | `sin(2*pi*s*(0.25 + 1.75*Y))` |
| Ring | `s + (s*a - s)*Y` |
| Saturate | `tanh(s*(1 + 12*Y))` |

The DC blocker uses the source's 12 Hz coefficient. The state-variable filter
runs continuously even when its output selector is Bypass. Cutoff is
`30*600^X` Hz, capped at 0.40 times the sample rate, with damping coefficient
`k = 2 - 1.7*W`. Low-pass, band-pass and high-pass taps retain their `tanh`
output shaping. **Filter Bypass returns the DC-cleaned signal**; it does not
skip the DC blocker or discard the filter's state.

### Host differences and gain

A newly assigned lane or node initializes the smoothed controls to its stored
patch values. Droid continuously slews its part controls while silent. Later
parameter changes and note replacements retain the shared control history.
The tracker uses its existing primary/release-tail allocation rather than
Droid's eight voices per part.

Each Rust lane or node starts its own control clock when that state is
initialized. The C++ host uses one global counter for all four parts. The
16/32-sample cadences and elapsed-time recurrent rate are preserved within
each Rust part; ordinary note events do not restart that clock.

Occupied-voice retriggers use the same bounded convex crossfade as stage 1,
with a 3 ms exponential time constant. The original C++ adds a decaying old
sample to the new attack; the bounded blend prevents repeated dense triggers
from accumulating that residual. A separately retained spillover voice uses
the existing tail path. The Rust graph additionally flushes DC state below
`1e-20`; Droid flushes only the state-variable filter's low and band states.
Inaudibly small control differences and crossfade weights also stop before
the subnormal range.

The sources return normalized mono audio with envelope, velocity and Level.
Droid's fixed 0.10 part-mix trim and `0.8*tanh` stereo master are not duplicated
inside these voices. Leviathan's established lane gain, pan, inserts, sends
and master handling remain in charge. The graph output copies the same mono
sample to left and right; this stage does not add a stereo spread or change
existing pan settings.

This stage does not import the Droid performance-file layout, Alpha/Beta
route matrix, four-part MIDI allocation, cross-part coupling or custom model
loading. Patch graph CV and named controls provide the exposed modulation
paths described above.

### Stage 2 reference verification

All references use the pinned author's C++ source. Three generators include
the original headers directly; the fourth inserts observers in `synth.hpp`
without transcribing its DSP equations.

| Fixture | Coverage |
| --- | --- |
| `droid_coupled_455a9a3.bin` | 39 resonator/coupled-phase cases: normalized endpoints, initial/reset state, signed phase movement and two-second unexcited tails at 44.1/48/96 kHz |
| `droid_spectrum_455a9a3.bin` | All 352 decoder and 36 recurrent weights, 89 decoder cases, nine 128-frame spectral traces, and recurrent checkpoints at 8/44.1/48/96/192 kHz |
| `droid_graph_455a9a3.bin` | All 16 shaper/filter combinations at three rates, 256 consecutive samples each, plus four tiny-state cases; DC steps, high cutoff, resonance, ring input and silence |
| `droid_dynamic_455a9a3.bin` | 48 complete 2,048-frame voice trajectories: four sources, three rates and four paired shaper/filter variants, with sparse recorded checkpoints |

The dynamic generator first checks **bit-identical f32 stereo output** between
unmodified and instrumented C++ builds for twelve public-event, 2,048-frame
traces. Its reference voices start at specified direct X/Y/Z/W controls, then
change the control target at frame 701, recurrent depth at 1109, gate at 1536
and neural mix at 1793. Recorded values include source and graph output,
envelope, phases, resolved controls, filter coefficients, neural mix, graph
state and actual post-envelope voice output.

Replaying all 48 full voice trajectories through the Rust wrapper produced a
worst observed normalized output error of **7.45e-7** at the recorded
checkpoints; every observed envelope was bit-equal. This comparison removes
only Droid's documented 0.10 part-mix trim. It tests the shared clocks, control
slew, source/graph order, note release and neural deactivation together. The
isolated coupled-source tests also compare each recorded update from the C++
state, with separate longer boundedness and per-sample decay checks.

The local no-std elementary functions keep source arguments and state in f32
and use wider intermediates for mathematical polynomial evaluation. These
measurements establish agreement for the observed cases. They do not claim
bit-identical nonlinear trajectories for every parameter setting, full Droid
stereo-master parity, or a listening comparison.

To regenerate all four stage 2 fixtures from the clean pinned checkout:

```sh
python3 tools/droid_coupled_reference.py \
  --source /path/to/Leviathan_Droid \
  --output /tmp/leviathan-droid-coupled
cmp /tmp/leviathan-droid-coupled/droid_coupled_455a9a3.bin \
  crates/leviathan-dsp/tests/fixtures/droid_coupled_455a9a3.bin

python3 tools/generate_droid_spectrum_reference.py \
  --source /path/to/Leviathan_Droid \
  --output /tmp/leviathan-droid-spectrum
cmp /tmp/leviathan-droid-spectrum/droid_spectrum_455a9a3.bin \
  crates/leviathan-dsp/tests/fixtures/droid_spectrum_455a9a3.bin

python3 tools/generate_droid_graph_reference.py \
  --source /path/to/Leviathan_Droid \
  --output /tmp/leviathan-droid-graph
cmp /tmp/leviathan-droid-graph/droid_graph_455a9a3.bin \
  crates/leviathan-dsp/tests/fixtures/droid_graph_455a9a3.bin

python3 tools/generate_droid_dynamic_reference.py \
  --source /path/to/Leviathan_Droid \
  --output /tmp/leviathan-droid-dynamic
cmp /tmp/leviathan-droid-dynamic/droid_dynamic_455a9a3.bin \
  crates/leviathan-dsp/tests/fixtures/droid_dynamic_455a9a3.bin
```

Each generator checks the source commit and hashes and emits provenance
metadata alongside its binary. The fixtures regenerated byte for byte. C++
is required only for regeneration; building and running the Rust application
does not require it.

#### Stage 2 local validation

The integrated stage 2 change passed all four repository gates on Linux with
Rust 1.100.1, using the default development/test profiles and zero compiler
warnings. The branch includes main through `c390076` (the merged file/CLI
fixes), including the preceding classic Droid, probe and Drive changes.

```sh
cargo check -p leviathan-core --no-default-features
cargo check -p leviathan-dsp --no-default-features
cargo build --workspace --all-targets
cargo test --workspace
```

Workspace result: **1,531 passed, 0 failed, 4 existing ignored tests**. The
change adds 31 tests and extends existing registry, persistence, export and
Heavy rejection tests. The four reference fixtures regenerate byte for byte.
Tracker/graph routing, shared clocks, tail history, resets, masked controls,
morphs, persistence and exports are covered by the integrated tests.

Native desktop GUI interaction, physical audio latency and
listening comparisons have not been verified in this environment. The UI
instructions describe the implemented menu, inspector and port behavior.
Cross-platform Linux/macOS/Windows and Android verification runs in the
repository CI; the PR records those results separately.

## Stage 3: Granular memory and Spectral imprint

These two sources use **live recorded audio**, shared by tracker lanes and
Patch Studio nodes. Granular memory plays short overlapping grains at the
note's pitch. Spectral imprint analyzes a short recording window and maps
its eight complex coefficients onto harmonics of the played note. Neither
source substitutes an existing REWORK or Séance algorithm.

### Capture and playback

1. Open **Droid memory…** from **Studio → Samples** or the lane inspector.
2. Select a bank, choose its **Capture input**, and choose **Record**. Play
   the source; the bank tabs display the available duration.
3. Choose **Hold / freeze** to keep that audio. Recording and overdubbing
   continue while transport is stopped, so Stop alone does not freeze a bank.
4. Select **Droid Granular Memory** or **Droid Spectral Imprint** in Lane
   Patch, or add that source through **+ Synths & Capture → Leviathan Droid
   Graph**. Select the recorded **Read Bank** and play a note.

All eight banks start empty and in Hold. Empty memory produces no source
signal. A default memory instrument reads bank 1. The lane-inspector memory
button opens the bank corresponding to that lane; it does not silently change
the instrument's separate Read Bank control.

| Setting | Behavior |
| --- | --- |
| Hold / freeze | Stops writing and freezes both the cursor and capture DC state |
| Record | Writes new samples, replacing the oldest after the bank fills |
| Overdub | Blends the new sample with the overwritten cell once the bank is full |
| Capture input | Own lane, a specified lane 1–8, or Modular aux |
| Overdub retention | Normalized 0–1; the actual old-sample weight is `0.85 * retention` |
| Clear this bank | Immediately invalidates its history and resets shared imprint spectra; it does not change the capture mode |

The host provides eight banks for Leviathan's eight lanes; Droid provides
four for its four parts. Every lane and node can read any bank, and multiple
readers share one recording. Each bank has exactly one selected writer.
There is no node-order-dependent choice between competing writers.

**Capture tap and stereo:** lane capture reads the final stereo source after
source processing (including lane Sweep/Splice) and modular lane returns,
before the lane effect strip, EQ/Drive, fader, mute and pan. Modular aux is
captured before the master bus. Each recording explicitly uses `(L + R) / 2`.
This changes only the bank's mono recording: it does not alter either channel
of the source's playback, its pan, width, level or effects. Opposite-polarity
left and right content can cancel in this mono recording. A muted lane can
still supply a recording.

Every tracker voice, release tail and graph node reads the existing history
first. The rack writes the current frame to every armed bank only after all
readers finish. Self-capture and loops between banks therefore use past audio;
an empty self-capture loop remains silent. Capturing a graph return does not
depend on which reader node runs first.

### Tracker macros and node controls

| Instrument | Badge / stable ID | Saved slug | P6 | P7 |
| --- | --- | --- | --- | --- |
| Droid Granular Memory | DGRN / 32 | `droid_granular` | Read bank; nearest of eight values from 0 to 1 | Forward below 0.5, Reverse at or above 0.5 |
| Droid Spectral Imprint | DIMP / 33 | `droid_imprint` | Read bank; nearest of eight values from 0 to 1 | Release, `5 + 2000*p*p` ms; default 0.2 → 85 ms |

P0–P3 are the source's X/Y/Z/W controls, retaining the 12 ms slew. P4 and P5
are the existing Droid Shaper and Filter selectors. Both compact instruments
have a 4 ms attack and Level 0.7; Granular also keeps an 85 ms release. The
node exposes Attack, Release and Level independently, with Read bank for
both sources and Reverse grains for Granular. Saved nodes retain these
fields; older nodes default to bank 1 and Forward. Existing source enum
values and all previous machine IDs/slugs keep their meanings.

| Macro | Granular memory | Spectral imprint | Shared graph role |
| --- | --- | --- | --- |
| X | Lookback across the range where a complete grain fits | Lookback across complete 128-sample windows | Filter cutoff |
| Y | Desired grain duration `12 + 168*Y*Y` ms | Harmonic tilt exponent `1.5*(Y - 0.5)` | Shaper drive |
| Z | Pitch offset `24*(Z - 0.5)` semitones | Phase offset `90*(Z - 0.5)` degrees | Ring-modulator ratio |
| W | Up to ±18% lookback jitter and increasing grain overlap | Spectrum persistence; each ramp moves `1 - 0.9*W` toward the target | Filter resonance |

Lookback zero selects the newest complete grain/window; one selects the
oldest. The graph's existing V/Oct, Gate, Velocity, XYZW CV, Amp CV and Reset
ports remain available. Phase CV affects the Imprint read phase; Granular
playback addresses come from its grains and ignore Phase CV. Reset restarts
the node's synthesis and note-seed history but does not erase the shared
banks. Use Clear this bank for that operation.

### Preserved memory algorithms

**Rolling capture** allocates `2 * clamp(sample_rate, 8000, 192000)` mono f32
cells per bank before rendering. That is two seconds at ordinary supported
rates; above 192 kHz the source's capacity cap gives less than two seconds.
The capture DC coefficient still uses the actual stream rate. At 48 kHz,
eight banks occupy 3,072,000 bytes of PCM, outside `SynthRack` and its voices.
One 8 KiB imprint analyzer is also host-owned and shared.

Recording removes DC with the source's 12 Hz one-pole estimate, applies
`tanh(2 * clean_input)`, and then mixes the valid overwritten sample for
Overdub. Retained history is used only after this generation fills the whole
bank. Clear changes a generation and valid count in constant time; it does
not zero millions of samples in the callback. Absolute sample addresses
reject cleared, overwritten and future locations. Nonfinite input becomes
silence. The Rust port additionally recovers its DC state if finite extreme
inputs overflow, so a malformed sample cannot poison later valid capture.

**Granular memory** preserves the original two grains per note, xorshift
jitter, sine-squared windows and 0.5 weight per grain. It waits for at least
64 recorded samples. Speed is the played-note frequency divided by
261.625565 Hz, multiplied by `2^(2*(Z - 0.5))`, then clamped to 1/8–4×.
C4 with Z=0.5 plays at the recorded speed. A grain is shortened to fit the
available history and must still have at least eight samples. Direction
applies when a grain spawns; already running grains keep their direction.
Capture can overwrite old addresses while a grain is running, in which case
those reads return silence. Bank or generation changes discard stale grains
before another sample is read.

**Spectral imprint** requires 128 recorded samples. Every 256 samples, an
active part reads one Hann-windowed, 128-sample window and analyzes eight
sine/cosine pairs. Harmonic h is weighted by `h^(1.5*(Y - 0.5))`; the sum of
coefficient magnitudes is capped at 0.85. Sixteen coefficients interpolate
over 256 samples, with W controlling persistence. That state advances once
before every sounding voice reads it, including an overlapping release tail.
Its harmonic reader retains the source's attenuation from 0.40 to 0.48 cycles
per sample. The 128-sample window and 256-sample cadence remain sample counts,
so their durations in seconds change with the stream rate.

Clearing any bank immediately resets every active part/node's imprint, as
the original clear event does; it does not wait for the next analysis tick.
The next regular tick can analyze an uncleared bank again. A paused
Composition node observes that clear on its first resumed sample. Ordinary
notes retain the part's spectrum and clock. Granular notes retain independent
grains while sharing the part's live XYZW, read bank and direction. After an
engine change, a retired tail uses its saved part and last parameters.

The source's granular seed hash is retained with default program seed 64.
Leviathan supplies a per-part note counter and stable lane/node identity in
place of Droid's global MIDI note age and four-part allocator. Resetting the
part resets this counter. Consequently interleaving notes on unrelated
lanes/nodes does not perturb another part's jitter sequence. It is a documented
host allocation difference, not a claim that every Droid performance will
choose identical random grain positions.

The source, shaper, DC removal, continuously running SVF and note envelope use
the same graph implementation as stage 2. Its bounded retrigger fade,
stored-control initialization and local part clocks also apply here.

**Capture gain:** Droid records its part sum after its fixed 0.10 voice trim.
Leviathan's capture tap receives its normalized native source before the
lane mixer and does not insert that Droid trim. The `tanh(2*x)` capture curve
is preserved. Consequently recording an internally generated instrument at
the same knob settings can drive this nonlinear capture differently from
Droid. No compensating gain, pan or width adjustment is silently applied.

### Saving, clearing and export

Project files save `instruments.droid_memory`: mode, capture source and
retention for each bank, plus the source voice/node read-bank controls.
They do **not** serialize bank PCM. Missing settings in old projects use
empty, held banks. Stop and transport Reset retain bank contents; a bank
still in Record/Overdub continues to write, including silence. Loading or
replacing a project and restarting the audio device erase the live banks.

Native WAV/stem export constructs fresh empty banks, then captures the song's
selected sources while replaying its saved settings through the same rack.
This reproduces a session started empty with those settings. A bank manually
recorded earlier and then saved in Hold is not present in a fresh offline
render. For durable audio from that state, use the existing capture/take
workflow. The new bank interface does not silently turn live recordings into
stored samples.

Heavy/Pure Data still has no implementation for either memory voice or the
Droid graph node. Preflight rejects them before writing a bundle. This stage
adds `AudioCommand::SetDroidMemory` and `AudioCommand::ClearDroidMemory` and
reuses existing project replacement and keyboard shortcuts.

The example voice renderer adds **07-droid-memory**, with default and swept
passages for both sources. Its bank is explicitly filled with a two-second
synthetic 220–880 Hz sine sweep through the normal capture processor, then
held. It retains the existing Droid demo trim and whole-file normalization;
the original 64-entry voice tour is unchanged.

### Stage 3 reference verification

The reference tools compile the pinned author's C++ implementation. They
record actual source execution, rather than a second translation of its
equations.

| Fixture | Coverage |
| --- | --- |
| `droid_memory_455a9a3.bin` | Five rates from 8–192 kHz, 70 capture events and 30 half-second granular trajectories; wrap, Overdub, stale addresses, clear, bank/direction/control changes, grain state and PRNG |
| `droid_imprint_455a9a3.bin` | 128 kernel impulse responses, 675 analyses at 8/48/192 kHz and 846 interpolation checkpoints from nine 1,075-frame traces |
| `droid_memory_graph_455a9a3.bin` | 24 complete 3,072-frame voices at 44.1/48/96 kHz with 268 checkpoints each; continuous capture, four shaper/filter pairings, bank/direction/control changes, selected/unselected bank clears and note release |

The isolated granular replay measured maximum observed audio error
**5.96e-8** and grain-position error **7.28e-12**. Imprint coefficient analysis
error was at most **5.96e-8**; the observed interpolation states were bit-equal
and the maximum rendered imprint-sample error was **1.40e-9**.

The complete voice replay measured a maximum normalized output error of
**3.58e-7**, graph-state error **9.24e-7**, and shared-imprint probe error
**1.83e-7**. Envelopes were bit-equal at every observed checkpoint. This
comparison feeds identical external recordings into both implementations
and removes only Droid's documented 0.10 output trim; it does not claim that
the different native capture taps produce identical recordings. Before
recording this fixture, six 4,096-frame public-event stereo traces with
dual-part capture must be bit-identical between the original and instrumented
C++ builds. All three stage 3 fixtures regenerate byte for byte.

Regenerate with `tools/generate_droid_memory_reference.py`,
`tools/generate_droid_imprint_reference.py`, and
`tools/generate_droid_memory_graph_reference.py`, passing
`--source /path/to/Leviathan_Droid --output /tmp/<fixture-name>` to each, then
compare the emitted `.bin` against its checked-in file. The metadata records
the pinned source hashes, compiler/flags and fixture hash. C++ remains a
regeneration-only requirement.

Host regressions cover capture ordering, shared readers, source stereo,
pre-fader capture under mute, Clear/Hold/transport/project lifecycle,
saved settings, native renders and Heavy rejection. The PR records the
completed local and cross-platform gates.

#### Stage 3 local validation

All four repository gates passed on Linux with Rust 1.100.1 and the default
development/test profiles, based on main `2379599` (including the merged
stage 2 port and probe/Drive/sweep test additions):

```sh
cargo check -p leviathan-core --no-default-features
cargo check -p leviathan-dsp --no-default-features
cargo build --workspace --all-targets
cargo test --workspace
```

Workspace result: **1,586 passed, 0 failed, 4 existing ignored tests, zero
compiler warnings**. This stage adds 21 tests and extends existing
registry, control, persistence and export coverage. The full live-versus-WAV
comparison is sample-exact at 44.1/48/96 kHz after saved-project reload, with
nonzero output from both compact and graph memory sources. The demo renderer
also produced all four audible memory passages without clipping before its
normal whole-file normalization.

Native GUI interaction, physical audio latency and listening comparisons
were not exercised. The PR records remote desktop and Android CI separately.

## Remaining stages

| Stage | Scope | Main integration requirement |
| --- | --- | --- |
| 4 | Droid ROM/Twin compatibility and complete programmable-source coverage | Compare Droid's tables, mip levels and Twin controls with existing OTIS/OT2, retaining distinct Droid behavior where necessary |

ROM/Twin compatibility and remaining programmable sources are not implemented
by these stages. Custom model import and Droid's cross-part coupling also
remain outside the completed ports.
