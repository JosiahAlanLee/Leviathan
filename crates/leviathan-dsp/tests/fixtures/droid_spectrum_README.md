# Droid spectrum reference

`droid_spectrum_455a9a3.bin` observes the author's unchanged `neural.hpp`,
`neural_weights.hpp`, `recurrent.hpp` and `program.hpp` from
[Leviathan_Droid at 455a9a300db925c5640ad34080f2a59b0a8a6970](https://github.com/JosiahAlanLee/Leviathan_Droid/tree/455a9a300db925c5640ad34080f2a59b0a8a6970/app/src/main/cpp).
Copyright (c) 2026, Josiah Alan Lee; see the repository's `CLEANROOM.md` for the
author-requested source adaptation and license provenance.

The generator compiles the original headers with a driver that calls
`SpectralDecoder::decode`, `NeuralState::{target,advance,sample}` and
`RecurrentState::{reset,advance}`. The source equations are not transcribed or
instrumented. Both the checkout commit and all four included header hashes
must match before compilation. The accompanying JSON records these hashes,
compiler and flags, fixture hash and the actual factory default coefficients.

## Coverage

- All 352 decoder weights and 36 recurrent weights, checked bit for bit.
- 89 decoder inputs: the actual `Program{}.target()` default, zero, midpoint,
  one, single-control variations, every hypercube corner, 64 deterministic
  pseudorandom controls and finite inputs outside the normalized range.
- Nine 128-sample interpolation/render traces at increments 0, 0.01, 0.04,
  0.055, 0.12, 0.20, 0.40, 0.44 and 0.48 cycles/sample. These include inactive
  sine fallback, a target change during a 32-sample ramp, settling, fade to
  zero wet mix, and reactivation. Harmonics fade between 0.40 and 0.48
  cycles/sample as in the source.
- Recurrent state at 8, 44.1, 48, 96 and 192 kHz. Each rate has 64 checkpoints
  of 64 `advance` calls, alternating elapsed intervals of 16, 32, 64 and 80
  samples; controls and wet depth change during the run. Each trace includes
  a reset. The observed remainder of the 100 Hz clock is stored as f64.

Rust tests compare coefficients within `1.5e-7`, harmonic output within
`3e-7`, recurrent output within `4e-7` and recurrent state within `5e-7`.
The f32 ramp state and f64 clock remainder must match exactly. Separate tests
cover the local elementary functions, immutable shared sampling, spectral
attenuation, recurrent zero-depth history, timing partitioning and malformed
input bounds. The source's nominal 0.85 coefficient norm has normal f32
rounding: the tested bound is `0.8500004`, covering source observations.

This fixture establishes agreement with the specified small models and their
control/render stages, not a full stereo-host, model-training, custom-weight
file import or listening comparison. The Rust model uses one static set of
factory weights. Existing source history must be owned by the host lane/node
and retained across its individual notes. A malformed Rust recurrent elapsed
interval is ignored when nonfinite/negative, or capped at one second, so a
single audio-thread call cannot initiate an unbounded catch-up loop. Ordinary
source intervals are unaffected.

## Regeneration

```sh
python3 tools/generate_droid_spectrum_reference.py \
  --source /path/to/Leviathan_Droid \
  --output /tmp/leviathan-droid-spectrum-reference
cmp /tmp/leviathan-droid-spectrum-reference/droid_spectrum_455a9a3.bin \
  crates/leviathan-dsp/tests/fixtures/droid_spectrum_455a9a3.bin
```

The binary begins with `LDSPC001` and uses little-endian numbers. It stores the
388 f32 weights, counted decoder records, counted spectrum traces, then counted
recurrent traces. `tools/generate_droid_spectrum_reference.py` and the reader
in `droid_spectrum.rs` specify each field. C++ is needed only for regeneration;
the normal Rust build/tests read the checked-in fixture.
