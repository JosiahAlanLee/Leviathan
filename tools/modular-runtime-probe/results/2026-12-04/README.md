# Recorded measurements: 2026-12-04

The final shared-table implementation reduces the repeated heavy spectral bursts at 48 kHz. It does not establish that every buffer meets its deadline. The admitted fixture with two stereo 4096-point nodes still exceeds the 96 kHz / 64-frame budget repeatedly.

Baseline: `e397ba808c883c34bdbc985c5148b49ca652116a`, with the same measurement harness added. The changed implementation was frozen before compilation; its exact file hashes are in `source-after.sha256`. The final tables use all three runs from that snapshot. Earlier optimization sweeps informed implementation choices; a cleaner earlier run has not been substituted for a final result.

## Actual callback body at 48 kHz

Fixture: six active synth lanes, two stereo 4096-point Séance nodes, each with two Freeze slots, Scramble, and Bridge. P99 is the median of the three run P99 values; maximum is the worst block across all runs. Miss counts include every measured block. Times are microseconds.

| Frames | Budget µs | P99 before → after µs | Max before → after µs | Misses before → after | Blocks | Max first block after µs |
|---|---:|---:|---:|---:|---:|---:|
| 64 | 1333.33 | 1544.88 → 1056.67 | 6412.82 → 1615.12 | 266 → 4 | 4500 | 422.91 |
| 128 | 2666.67 | 1771.02 → 1205.58 | 4566.95 → 2309.30 | 12 → 0 | 2250 | 409.81 |
| 256 | 5333.33 | 1721.37 → 1432.81 | 2089.46 → 1626.20 | 0 → 0 | 1125 | 557.78 |

## Actual callback body at 96 kHz

This is an after-only capacity check using the same frame counts and FFT sizes, with half the 48 kHz time budget. It is not a before/after comparison.

| Frames | Budget µs | P99 µs | Max µs | Misses / blocks | Max first block µs |
|---|---:|---:|---:|---:|---:|
| 64 | 666.67 | 1025.00 | 2243.22 | 287 / 4500 | 371.18 |
| 128 | 1333.33 | 1143.66 | 2142.77 | 10 / 2250 | 754.86 |
| 256 | 2666.67 | 1593.82 | 4296.10 | 2 / 1125 | 681.17 |

## Controls and cold captures

The disabled-graph control still renders all six active lanes through the callback body. Its final results show that isolated overruns also occur without a spectral graph; these logs do not trace the operating-system scheduler and cannot assign the cause of each outlier.

| Rate / frames | Disabled P99 µs | Disabled max µs | Misses / blocks |
|---|---:|---:|---:|
| 48000 / 64 | 123.95 | 1362.49 | 1 / 4500 |
| 48000 / 128 | 212.09 | 1779.60 | 0 / 2250 |
| 48000 / 256 | 538.23 | 2678.15 | 0 / 1125 |
| 96000 / 64 | 107.91 | 931.98 | 1 / 4500 |
| 96000 / 128 | 227.00 | 671.55 | 0 / 2250 |
| 96000 / 256 | 491.17 | 769.26 | 0 / 1125 |

The ordinary warmup is 8192 frames. `startup_us` measures only the first callback block containing project installation and transport start; it does not mean the first spectral analysis hop. An additional after-only 48 kHz pass uses one block of warmup, putting the first FFT jobs and Freeze captures into the measured interval. It is saved as `callback-cold-after-48k.log`.

| Frames | Cold-capture P99 µs | Max µs | Misses / blocks |
|---|---:|---:|---:|
| 64 | 1043.44 | 1907.93 | 2 / 4500 |
| 128 | 1205.27 | 6909.59 | 4 / 2250 |
| 256 | 1500.91 | 2442.89 | 0 / 1125 |

All observed first callback blocks in the final ordinary 48/96 kHz passes fit their corresponding budgets. The cold-capture pass still contains occasional overruns; it does not establish a worst-case scheduling guarantee.

## Allocation, memory, and stack checks

Every standalone measured installation, repeated installation, reset, warmup, graph render, and native render reported zero allocations, deallocations, and reallocations. The callback-body test does not instrument the allocator, and its columns explicitly say `unmeasured`. The full 54-case standalone comparison and all 162 rows for each version are included.

| Object or storage | Baseline bytes | Final bytes |
|---|---:|---:|
| PatchGraph | 1,996 | 1,996 |
| PatchState | 171,384 | 171,384 |
| SeanceRow | 312,008 | 316,112 |
| PatchState plus four mono rows (two stereo nodes) | 1,419,416 | 1,435,832 |
| Shared read-only FFT table | 0 | 16,384 |
| SynthRack | 260,000 | 260,000 |
| SampleBank | 65,632 | 65,632 |

The four-row payload grows by 16,416 bytes; the FFT table is shared once per process. These object/payload counts exclude allocator bookkeeping, host owner structs, thread stacks, sample assets, and other application storage.

| Direct full Context construction on a 2 MiB stack | Baseline | Final |
|---|---|---|
| Debug | Passed | Passed |
| Release | Passed | Passed |

An intermediate implementation stored separate 16 KiB twiddle arrays in every row and increased each row to 332,496 bytes. That version overflowed a 2 MiB debug constructor stack, including in a scratch-only storage-only check. The preserved `setup-debug-intermediate-failed.log` and matching intermediate hashes document that failure. Moving the exact FFT values into the shared immutable table fixed this measured regression. It is not a current failure. The normal native host retains its existing 16 MiB setup helper; the measured callback bodies render on explicit 2 MiB worker stacks.

## Reproduction and scope

Use the commands in the probe README. All ordinary cases use three runs, 96,000 measured frames per case, 8192 warmup frames, and 64/128/256-frame blocks. At 48 kHz this is two seconds per run; at 96 kHz it is one second. The cold pass changes only `LEVIATHAN_SEANCE_PROBE_WARMUP=64`, which rounds up to one block for each size.

The callback test calls the real `RtAudioWorker::render_output`, including command-ring draining, transport, synthesis, patch processing, master effects, scopes, stereo buffer writing, and telemetry publication. An unchanged master-send command is queued every 32 blocks outside the timer; applying it is timed. Telemetry is consumed after each block. The standalone native path is separately measured and is not used as a substitute for the callback body.

No CPAL/device stream was opened. MIDI input, capture, and optional shader CV channels are inactive. Buffers are rendered as fast as possible; this measures computation on this VM, not hardware delivery or Android performance. Collaborators held CPU-heavy work during timing, but external host load and preemption were neither controlled nor traced. The zero-miss cases, percentiles, and maxima describe these finite runs only.

See `environment.txt`, `source-before.sha256`, and `source-after.sha256` for the compiler, host, source parent, and snapshot provenance. Raw logs are retained alongside the comparison tables.
