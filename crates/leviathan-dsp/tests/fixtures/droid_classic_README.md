# Droid classic reference fixture

`droid_classic_455a9a3.bin` contains observed output from Josiah Alan Lee's
Leviathan Droid C++ implementation at commit
`455a9a300db925c5640ad34080f2a59b0a8a6970`.

Regenerate with `tools/generate_droid_reference.py` as described in
[`docs/DROID_PORTS.md`](../../../../docs/DROID_PORTS.md). The generator checks
the source commit, a SHA256 of `synth.hpp`, an unmodified native source tree,
and equality between unmodified/instrumented public-event render traces.
The observer records actual source output; it does not reimplement expected
oscillator formulas.

Format (all numeric values little endian):

- Eight-byte magic: `LDREF001`.
- `u32` case count, `u32` samples per case.
- Per case: `u32` engine, sample rate, MIDI note; `f32` frequency, X, Y.
- Per sample: six `f32` values: raw oscillator, envelope, phase, modulator phase,
  third-partial phase, previous raw feedback sample after update.

There are 32 cases with 32 samples each (25,360 bytes). Reference C++ build
flags are `-std=c++17 -O2 -fno-fast-math -ffp-contract=off`.

Copyright (c) 2026, Josiah Alan Lee. BSD-3-Clause; see the repository license.
