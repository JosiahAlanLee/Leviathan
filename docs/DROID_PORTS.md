# Leviathan Droid synth ports

This series brings the author's C++ Droid instruments into the Rust tracker.
The source reference is
[`Leviathan_Droid` at `455a9a3`](https://github.com/JosiahAlanLee/Leviathan_Droid/tree/455a9a300db925c5640ad34080f2a59b0a8a6970).
The first stage adds four compact lane instruments. It does not replace any
existing Rust instrument or change its rendering.

## Stage 1: four classic voices

Choose an instrument in **Lane Patch**, then edit its eight macros. The same
parameters support per-step SoundLocks, named lane-macro controls and morphs.
Step machine locks can switch between these voices and existing instruments.
Project saving retains the machine slug, macro values and numeric step locks;
WAV export uses the same rack implementation and names stems with the slug.

Heavy/Pure Data export has no model of these four voices yet. Its preflight
rejects Droid lane assignments or active machine locks in the exported patterns
before writing a bundle, with native WAV/stem export as the alternative.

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

## Preserved behavior and host differences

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

## Reference verification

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

### Local validation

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

## Remaining stages

| Stage | Scope | Main integration requirement |
| --- | --- | --- |
| 2 | Resonator lattice, Coupled phase, Neural spectrum, Recurrent spectrum | Reuse each Rust core in tracker and patch graph; preserve source → shaper → filter behavior, shared spectrum state and separate 32-sample/100 Hz clocks |
| 3 | Granular memory and Spectral imprint | Host-owned rolling capture buffers, explicit capture routing, causal reads, bank clear/version handling and note-pitched playback |
| 4 | Droid ROM/Twin compatibility and complete programmable-source coverage | Compare Droid's tables, mip levels and Twin controls with existing OTIS/OT2, retaining distinct Droid behavior where necessary |

Neural and recurrent sources are small learned harmonic/control models, with
352 and 36 fixed weights respectively. Their state belongs to the Droid part,
not each note, which must be accounted for when supporting chords and tails.
The resonator source is unrelated to the existing ByteBus Lattice sequencer.
Granular memory is live capture/playback, while Spectral imprint maps bins from
a short recording window onto the played note's harmonics; neither is simply
a rename of REWORK or Séance. Those stages remain unimplemented in this PR.
