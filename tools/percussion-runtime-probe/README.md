# Leviathan percussion release probe

This standalone measurement program links the actual `leviathan-core` and `leviathan-dsp` source tree. It measures rack and modular percussion rendering without changing production source, serializing sessions, opening an audio device, or depending on the desktop app.

## Reproduce

From the repository root, with Python 3.12 or later, Git, and Rust available in `~/.cargo/bin` or `PATH`:

```sh
python3 tools/percussion-runtime-probe/run_probe.py
python3 tools/percussion-runtime-probe/run_baseline.py --ref e7f9966
```

Both wrappers default to this checkout as `--repo` and `tools/percussion-runtime-probe/results/` as `--out`. Generated manifests, logs, results, and binaries are ignored locally. Use `--repo /absolute/path/to/another/checkout` and `--out /absolute/path/to/results` to override them. The baseline commit must exist locally; select another local revision with `--ref` when needed.

To compile without running a timed measurement:

```sh
python3 tools/percussion-runtime-probe/run_probe.py --build-only --out /tmp/leviathan-percussion-probe
```

The main run defaults to 2,048 measured blocks per case, three rounds, and 128 warmup blocks. `--blocks`, `--rounds`, and `--warmup` change these values. `--build-only` builds without measuring. `--no-pin` leaves processor affinity unchanged; otherwise, on systems exposing CPU affinity, the measurement process uses the highest numbered logical CPU allowed by the environment. The first build requires any dependencies already to be cached because the wrapper uses Cargo's offline mode. These probes use only core and DSP with default features disabled.

`run_probe.py` creates a manifest pointing to the selected checkout and `main.rs`. It builds ordinary release code: optimization level 3, 16 codegen units, no LTO, no `RUSTFLAGS`, and the default target ISA. The production workspace has no custom release profile, so this uses its release defaults rather than host-specific SIMD flags. It records the compiler, Git HEAD/status, CPU information, and SHA-256 of all core/DSP Rust files and manifests, then rejects a run if those sources changed during compilation or measurement.

`run_baseline.py` reads a selected commit with `git archive`, compiles `baseline_memory.rs` against the disposable archive, and deletes the archive afterwards. It does not copy a worktree `.git` pointer or run Git writes. The measured baseline commit appears in `baseline-provenance.json`.

## Timing method

Every block represents **256 device frames**. Cases run at:

| Device rate | DSP factor | DSP rate | DSP frames per measured block |
|---:|---:|---:|---:|
| 48,000 Hz | 1 | 48,000 Hz | 256 |
| 96,000 Hz | 1 | 96,000 Hz | 256 |
| 48,000 Hz | 2 | 96,000 Hz | 512 |
| 96,000 Hz | 2 | 192,000 Hz | 512 |

The current audio host does not provide a global 2× runtime mode. Factor-2 rows are explicitly **simulated doubled-rate DSP workloads**, with two DSP frames for each nominal device frame. They exclude the CPU cost and sonic effects of an upsampler/downsampler. They exercise rates accepted by the actual public rack and graph APIs.

`Instant` measures wall time per block. Each row contains p50, p95, maximum, the block deadline, p95/mean budget use, processed DSP frames per second, and the number of blocks exceeding the nominal deadline. `raw.csv` has one row per case/round/rate. `summary.csv` uses the **median of the three per-round p50/p95 values**, median throughput and mean budget use, the worst observed maximum, and summed deadline/guard counts. Its quantiles are not a pooled quantile of all three rounds.

The measured loop includes CV construction, `black_box`, a checksum, peak/finite checks, and timing. `harness_only` exposes this overhead, which is not subtracted from the reported DSP cases. This is a single-threaded, as-fast-as-possible workload with warm code/data. Wall times include scheduler preemption and other activity on a shared virtual host; the results do not certify live audio deadlines.

## Cases

- `rack_classic6_idle`: six PERC lanes, no notes, Classic backends.
- `rack_bessel8_dormant`: six Bessel configurations, no lane has played a note.
- `rack_bessel8_settled` / `rack_beater8_settled`: a real strike on all eight lanes followed by 20 seconds of rendered release, then silent measurement. This exercises active lane bookkeeping and retired voices instead of only uninitialized lanes.
- `rack_bessel8_musical` / `rack_beater8_musical`: six active lanes, one of each authored preset, four strikes per second per lane with staggered timing and 10 ms gates.
- `rack_bessel8_dense` / `rack_beater8_dense`: the same presets, all gates alternate high and low on successive DSP samples. This intentionally extreme case triggers at half the DSP sample rate.
- `patch_membrane4_idle`: four admitted, unbypassed full membrane modules with no excitation or previous strikes.
- `patch_membrane4_settled`: the same graph after a strike and 20 seconds of rendered release.
- `patch_membrane4_musical` / `patch_membrane4_dense`: four full membranes, using the first four authored membrane presets and the corresponding trigger scheme.
- `patch_membrane4_beater4_musical` / `patch_membrane4_beater4_dense`: four full membranes plus four Beaters. Each Beater's Click Spike excites its corresponding membrane, all eight drum outputs reach the auxiliary output, and each Beater receives the tracker ByteBus. Both kinds also receive their direct gate.

Rack cases call `SynthRack::render_stereo_with_stems`, including rack mixing, the master bus, and stem taps, with dry lane channels. Graph cases call `PatchState::step_frame` and measure the graph by itself; they **do not include a simultaneous six-lane rack workload**. External Séance storage required by the current host API is allocated before each graph case but no Séance processor runs. GUI, audio device I/O, transport evaluation, optional release-tail rendering, and external insert/echo effects are not included.

## Allocation and memory checks

A global allocator records allocations, zeroed allocations, reallocations, deallocations, and allocated bytes during **first attacks, settling, warmup, and measured rendering**. Constructors, graph installation, results storage allocation, and result output occur outside that guard. The process fails if a guarded allocation/deallocation or nonfinite output occurs. This is evidence for the exercised render paths, not a proof for all host code.

`run.log` records `size_of` for the actual compiled public state types, including the rack, release tails, patch state, individual voices, parameter modes, sample bank, and required external Séance rows. These are fixed object sizes, not process RSS or total desktop-app memory. `baseline-memory.csv` permits an exact comparison to the selected baseline commit.

## Scope and example host

The initial review run used a virtualized **AMD EPYC 9V45 96-Core Processor** host with nine logical CPUs exposed to the process, x86-64 Linux, and Rust 1.100.1; its timed worker was pinned to logical CPU 8. This is an example measurement environment, not a hardware prerequisite. Each run records its actual compiler, platform, available CPU information, and affinity in `provenance.json`. The Rust probe is independent of the desktop app and the wrappers account for platform executable suffixes; CPU-model detail is more limited when `/proc/cpuinfo` is unavailable.

There are **no Android performance guarantees** in these measurements. A mobile device, another CPU architecture, sustained thermal limits, different buffer sizes, real audio scheduling, or simultaneous effects/UI activity require measurement on the target device. Dense-trigger scenarios are the specific stress workloads above, not a proof of the maximum cost over every parameter combination.

## Generated evidence files

- `main.rs`, `run_probe.py`: executable source and reproducible main build/run wrapper.
- `baseline_memory.rs`, `run_baseline.py`: baseline memory probe.
- `results/build.log`, `results/run.log`: release build and memory/guard diagnostics.
- `results/raw.csv`, `results/summary.csv`: all timing observations and aggregated results.
- `results/provenance.json`: exact sources, compiler, host and measurement settings.
- `results/baseline-memory.csv`, `results/baseline-provenance.json`, `results/baseline-build.log`: baseline comparison.
- `results/target/release/percussion-release-probe` (with `.exe` on Windows): the executable built for the current host.
