# Modular runtime measurement probe

This separate Cargo workspace measures allocation counts and block times without
adding measurement dependencies to the application. Run an optimized build:

```sh
cargo run --locked --release --manifest-path tools/modular-runtime-probe/Cargo.toml -- \
  --label baseline --rate 48000 --frames 96000 --warmup 8192 \
  --blocks 64,128,256 --runs 3 > baseline.log
```

Repeat the identical invocation against the changed source, using a new label and
output file. Keep the baseline executable or source checkout; a label alone does
not freeze its implementation. The default sample rate is 48 kHz. Use `--rate
96000` for an additional 96 kHz run. `--help` lists the fixtures; `--graphs
NAME,NAME` and `--scope graph|native|all` select a smaller comparison. `sizes`
prints object sizes, while `setup-2m` checks setup on an explicit 2 MiB stack.
Normal setup runs on a 16 MiB helper stack and rendering on a 2 MiB worker stack.

## Measured paths

- **graph:** the existing isolated graph probe, driven by deterministic stereo
  triangular input. It consumes every returned lane and master AUX output.
- **native:** `SongPlayer::step_sample` followed by
  `SynthRack::render_session_with_lan_word`, using the actual `PatchHost` trait
  and `RefCell` access pattern. All tracker lanes play a repeating sixteen-step
  pattern through OTIS, FM4, WEST, PERC, FS77, and K26 instruments, with unequal
  stereo pans and active delay/BEND sends. The normal lane mixer and master
  processing execute. The disabled graph provides an active-rack baseline.

The native path is the complete synthesis path for this fixture, **not a device
callback benchmark**. It excludes CPAL/backend work, MIDI, command-ring draining,
telemetry publication, shader routing, optional sampler/capture/splice state, and
OS/device scheduling guarantees. It does not establish Android performance.

The 4096-point fixtures separate one stereo FFT core, two Freeze slots, Scramble,
and Bridge; they expose the incremental cost of each stage through public APIs.
The combined case has two stereo nodes, each with two Freeze slots, Scramble, and
Bridge. This is a stressful admitted configuration, not an exhaustive worst case
for every legal graph or input spectrum.

The `disorder_one` fixture has one 32-site chain resonator; `disorder_two` has a
ring and a grid. Both receive unequal stereo excitation, changing pitch CV,
recurring strikes, and velocity CV. `disorder_two_modulated` adds continuous
coupling, disorder, excitation-position, and pickup-position CV on both nodes,
so its timing includes coefficient and pickup updates rather than only steady
playback. These fixtures are available in both graph and native scopes. The
`disorder_two_controlled` case drives the same four parameters through all eight
named control slots instead of CV cables; it measures application of prepared
control overlays, not score event compilation. The
isolated graph measurement consumes only the resonators' master AUX output;
untouched dry input cannot satisfy its non-silence check. All existing fixtures
keep their original input signals. The native scope retains its normal dry
lanes and master processing in addition to the resonators.

The Disorder installation checks also vary seed, topology, pitch, coupling,
disorder, and pickup position over 20 graph updates, checking zero heap activity
for those edits. To measure just these new cases after building:

```sh
cargo run --locked --release --manifest-path tools/modular-runtime-probe/Cargo.toml -- \
  --label disorder --rate 48000 --frames 96000 --warmup 8192 \
  --blocks 64,128,256 --runs 3 \
  --graphs disorder_one,disorder_two,disorder_two_modulated,disorder_two_controlled
```

These are bounded, reproducible capacity fixtures, not evidence that all legal
modulation programs meet a device's scheduling deadline. Run a second pass with
`--rate 96000` when comparing sample-rate cost, and avoid concurrent compilation
or other timing probes.

The [2026-12-06 Linux Disorder measurements](results/disorder-linux-2026-12-06.txt)
include the disabled baseline and all four Disorder fixtures at 48/96 kHz.
[Interpretation and measured limits](../../docs/DISORDER_RESONATOR.md#optimized-throughput-and-allocation-measurements)
retain the observed scheduling outliers as well as the zero-heap results.

## Reading the output

Each `measurement` line reports actual frame/block counts, callback budget, mean,
p50/p90/p95/p99/p99.9, maximum block time, count of blocks exceeding their budget,
and the first block after installation (`startup_us`). Percentiles use the
nearest-rank definition. With only a few hundred blocks, p99.9 approaches the
maximum; increase `--frames` for longer sampling. The default warmup is 8192
frames, rounded up to a whole block. All block sizes use the same warmup length
when it divides evenly.

Timing-log storage is allocated before the measured region and sorted after it.
Installation, repeated installation, reset, warmup, and rendering are checked
for zero allocations, deallocations, and reallocations. Every render must produce
finite, non-silent output; checksum and RMS are printed for comparison. Graph
parameter or latency changes can legitimately change those output values.

Wall-clock timing includes preemption and other processes sharing the VM. Keep
CPU load and build profile comparable. Report percentiles and maxima together;
average sample cost can hide synchronized FFT bursts. An isolated successful run
is not a real-time scheduling guarantee.

Compare two logs:

```sh
python3 tools/modular-runtime-probe/compare.py baseline.log changed.log
```

The comparison prints the median of each run's mean and p99, worst observed
maximum, summed deadline misses, and zero-allocation status. Missing cases fail
rather than being silently dropped.

## Native callback body

An intentionally ignored app test also measures the actual
`RtAudioWorker::render_output` entry point. Run it explicitly in release mode,
without other builds or timing probes running:

```sh
LEVIATHAN_SEANCE_PROBE_LABEL=baseline \
  cargo test --release -p leviathan-app --lib \
  audio::seance_callback_probe::callback_block_timings \
  -- --ignored --exact --nocapture --test-threads=1 > callback-baseline.log
```

This uses the same six active instruments, note pattern, mix, and heavy two-node
4096-point graph as the standalone native fixture, alongside a disabled-graph
control. Each measured block calls the real callback body: command-ring draining,
transport, synthesis, patch processing, master effects, scopes, stereo buffer
conversion, and telemetry publication. One unchanged master-send command is
queued every 32 blocks before the timer; the callback applies it inside the timer.
Telemetry is consumed after each timed block so its ring does not remain full.
Project preparation and timing-buffer allocation happen outside the timer. The
first block includes queued project installation and transport start and is
reported separately as `startup_us`. Setup uses a 16 MiB helper and rendering a
2 MiB stack.

The defaults are 48 kHz, blocks of 64/128/256 frames, three runs, 96,000 measured
frames per case, and 8192 warmup frames. Set `LEVIATHAN_SEANCE_PROBE_RATE`,
`LEVIATHAN_SEANCE_PROBE_BLOCKS` (comma-separated), `LEVIATHAN_SEANCE_PROBE_RUNS`,
`LEVIATHAN_SEANCE_PROBE_FRAMES`, and `LEVIATHAN_SEANCE_PROBE_WARMUP` to change them.
Keep these settings identical for a comparison. `compare.py` accepts the logs
from this test as well.

This test excludes the CPAL/device invocation and hardware scheduling. MIDI input,
capture, and optional shader CV output channels are inactive. It runs buffers as
fast as possible, so it measures callback computation under this fixture, not
the system's ability to deliver buffers on schedule. The app test has **no
instrumented allocator**: its heap columns say `unmeasured`, while the standalone
graph/native probe enforces zero heap operations. Neither probe establishes
Android device performance or an exhaustive maximum cost for all legal projects.

## Recorded run

The [2026-12-04 results](results/2026-12-04/README.md) include the matched 48 kHz
before/after runs, an after-only 96 kHz capacity check, an additional 48 kHz pass
that includes the first FFT jobs and Freeze captures, raw logs, and source hashes.
The final direct constructor passed explicit 2 MiB stacks in debug and release.
An intermediate per-row FFT cache exceeded the debug stack limit; the final
shared immutable table fixed that regression, and its failure log is preserved.
