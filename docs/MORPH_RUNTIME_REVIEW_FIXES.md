# Morph propagation and callback cost corrections

The sprint review demonstrated that a valid Aquifer output-gain snapshot did
nothing in the native patch host, while the same score control silenced it.
It also measured a broad per-sample lookup cost even for one neutral mixer
assignment. Native voice IDs had the same missing morph propagation.

## Runtime behavior

Patch scalar parameters and output gain now receive the effective performance
morph through the actual app `PatchHostBox` and shared DSP runtime. Native
OPM/OPZ registers, Jungle fields, Membrane/Beater fields and their output gains
resolve the same overlay. The saved settings remain the authored base.

Resolution order is score overlay, then snapshot A/B morph, then the target's
final representation. OPM/OPZ retain fractional automation until the final
register rounding; they do not quantize the score before applying morph.
Trigger/reset actions remain score events and are not synthesized by snapshots.
On-trigger physical parameters still take effect at their existing trigger
boundary. Unsupported topology/enum changes remain unavailable.

Full-depth snapshot entries now return their exact stored float at the selected
endpoint. Equal sides and unassigned targets return the base exactly rather
than introducing a rounding change through multiplication by the fader. This
can remove tiny floating-point differences at endpoints; it does not introduce
new gain stages or stereo processing.

## Prepared lookup and real-time ownership

`CompiledMorph` holds at most 64 distinct targets from the selected two
32-entry snapshots. It stores sorted A/B pairs, active-domain flags and lane
masks, including a separate mask for native voice IDs. The renderer skips
unrelated lane macros, mixer, inserts, master and optical parameters. Target
lookup uses binary search over the bounded table; interpolation remains
sample-accurate.

The audio worker owns the plan in its own startup-allocated box, outside
`SynthRack`. Bank replacement, A/B selection and project replacement rebuild
it in place. There are no new audio-thread allocations, locks, I/O or ownership
transfers. Existing retained command snapshots keep final Arc destruction on
the UI thread. The offline renderer prepares the identical plan before its
sample loop. `MorphLookup` also accepts the original bank as a reference path
for compatibility and exact-output comparisons.

No new keyboard shortcuts, project fields or `AudioCommand` variants are added.

## Verification

- Core tests cover all 64 disjoint targets, overlapping pairs, missing targets,
  pair replacement, cleared masks, and exact neutral/full-depth endpoints.
- Actual native-voice samples compare against score-control references for
  OPM, OPZ, Jungle, Membrane and Beater, including changes during a held note.
- A separate OPM/OPZ regression verifies fractional score/morph composition
  before register quantization.
- Compiled and reference renderers produce identical samples with changing
  score overlays and morph ramps across several domains.
- A real `RtAudioWorker` plus `PatchHostBox` now silences Aquifer with the reviewed
  gain snapshot. Bank/pair/project command changes invalidate the plan correctly.
- A combined native-FM/patch-gain morph ramp matches float WAV output exactly at
  44.1, 48 and 96 kHz through the actual live worker and export job; stem export
  uses the same path.

Focused app morph tests: 6 passed, zero warnings. Focused core/DSP tests and the
final mandatory workspace gates are recorded in the PR. An independent source
review caught the initial native-FM double-quantization issue; the correction
and its regression are included here.

## Measured cost

Run `cargo run --release -p leviathan-dsp --example morph_render_bench`.
The example renders the same six active voices and 96,000 measured frames per
case, after warm-up, with three alternating-order runs. Linux reports thread
CPU time; other systems report wall time with CPU columns set to zero. It
includes the host's conditional optical-resolution work, but excludes devices,
GUI, telemetry, patch nodes and command handling.

The raw [Linux measurements](review-fixes/morph-performance.log) give these
medians. Every case has the same output checksum.

| Active morph | CPU time/frame | Relative to no bank | One-core share at 48 kHz |
| --- | ---: | ---: | ---: |
| No bank | 2.253 microseconds | 1.00x | 10.82% |
| Empty bank | 2.193 microseconds | 0.97x | 10.53% |
| One neutral mixer target | 2.366 microseconds | 1.05x | 11.36% |
| 32 neutral voice targets | 3.695 microseconds | 1.64x | 17.73% |

The earlier review measured about 3.01x and 3.21x for the one- and 32-target
cases. These are workload-specific measurements from a virtual host, not a
hardware callback guarantee. No reduction in automation timing resolution was
used to obtain the improvement.
