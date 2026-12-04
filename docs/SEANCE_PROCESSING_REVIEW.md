# Séance processing and latency review

This follows the Modular Studio integration merged in PR #123 at `e397ba8`.
The original serial implementation and its measurements remain documented in
[the integration review](MODULAR_STUDIO_REVIEW.md). This change addresses its
aligned spectral-frame bursts without increasing the audio delay.

## Processing changes

Each row starts analysis on the same quarter-frame hop as before. A resumable
job copies the input oldest-first, performs the FFTs, runs the expander passes,
restores conjugate symmetry, and overlap-adds the inverse transform. The loops
that scale with FFT size are divided into charged work slices across at most
64 calls to `SeanceRow::step`. The former post-synthesis FIFO delay is now used
for this processing. Each frame writes to a fixed output position 64 samples
after its analysis boundary, independently of when its last slice finishes.

FFT twiddles use one immutable 16 KiB table evaluated at compile time, so
butterflies no longer recalculate trigonometry or duplicate that table in each
row. Its entries match the former runtime formula bit for bit at every supported
FFT stage. Scramble finds the original right-first spectral peaks
in two linear passes instead of repeatedly walking slopes from each bin. It
caches each peak's displacement and rotates complex samples directly, preserving
their phase without an unnecessary polar conversion. The deterministic seed,
epoch, physical Freeze-slot ownership, and left-to-right expander order remain.

Séance also uses the target's hardware square-root instruction on ordinary
x86-64 and AArch64 builds, with the existing portable approximation as a fallback.
This optimization is confined to the spectral scheduler; ByteBus/Namagiri keep
their existing helper and numerical results. Tests compare the accelerated path
with standard square root across normal exponents, subnormals and invalid inputs.

All storage is fixed-capacity and created outside the callback. There is no
worker queue, lock, heap allocation, or asynchronous result in the DSP path.
Native playback and WAV export run the same state machine. Work units bound the
algorithmic amount per slice; they are not a wall-clock guarantee on every CPU.
Transport reset and FFT-size changes still perform bounded fixed-buffer
reinitialization; the 64-slice invariant describes normal spectral-frame work.

## Audio latency and stereo

The [Séance behavioral manual](https://github.com/JosiahAlanLee/DSP_Emulation/blob/a369a4a16898068be769622231241722dc674e0f/vcv/seance/docs/MANUAL.md)
specifies `N - 1 + 64` samples. That contract is retained:

| FFT size | Samples | At 44.1 kHz | At 48 kHz | At 96 kHz |
| --- | ---: | ---: | ---: | ---: |
| 512 | 575 | 13.04 ms | 11.98 ms | 5.99 ms |
| 1024 | 1,087 | 24.65 ms | 22.65 ms | 11.32 ms |
| 2048 | 2,111 | 47.87 ms | 43.98 ms | 21.99 ms |
| 4096 | 4,159 | 94.31 ms | 86.65 ms | 43.32 ms |

Each graph node still has independent left and right rows with the same frame
grid, delay, seed and publication time. This change introduces no mono conversion,
crossfeed, channel staggering, or stereo widening. The dry/wet blend aligns its
two inputs at the listed delay.

Séance node **Bypass now selects its delayed dry output**. Previously the generic
node bypass returned immediate audio and reset the spectral rows. Keeping both
rows running preserves their Freeze and reconstruction state across a toggle.
Consequently bypass retains spectral CPU cost. With Bridge configured, bypassed
ACT stays connected at `0x00` with its clock low, preserving downstream ownership
of an external clock. The inspector explains these behaviors and shows latency
in samples and milliseconds at the actual audio rate.

There is no automatic compensation for separate direct and spectral graph paths.
Use the core's Dry/Wet control for a locally aligned blend; a separate direct
route mixed with its spectral return retains their timing difference. Automatic
graph compensation would also need defined behavior for feedback, control events,
lane taps and stems. The inspector explicitly identifies the current limitation.

## Control timing and edits

Frame parameters and the random frame index are captured at analysis admission.
An in-flight frame keeps that snapshot when RESET restarts the future frame grid.
Reconstruction continues, and callbacks of different block sizes produce the
same samples. MIX continues to select the sample-level dry/wet blend.

Bridge samples MASK once when its stage receives the frame, following the
[Bridge timing contract](https://github.com/JosiahAlanLee/DSP_Emulation/blob/a369a4a16898068be769622231241722dc674e0f/vcv/seance/docs/BYTE_BUS.md).
Its detector still measures the spectrum before applying its own mask. ACT and
its one-sample clock now publish at the fixed 64-sample deadline, **64 samples
later than the previous synchronous implementation**. Both stereo rows publish
together even when their signal-dependent work differs. ACT describes a processed
spectral frame, not the later audible arrival of every input sample. Patches that
feed ACT back into MASK or other controls can therefore change their timing.

Changing FFT size cancels the previous job and clears its spectral reconstruction
and held Freeze frames, while retaining the existing dry-history behavior. It is
an explicit reconstruction restart, not a seamless FFT morph.

## Regression evidence

- A frozen audio/activity fixture generated from pristine `e397ba8` exercises
  mixed expanders, parameter edits, physical Freeze ownership and RESET during
  a job. Audio is compared with a numerical tolerance; ACT is checked at its
  deliberate publication offset.
- Impulse tests check all four exact delays at dry, half and fully wet settings,
  as well as graph bypass. Stereo tests retain silent-channel isolation and
  identical publication samples.
- A 24-case matrix covers every FFT size with six-slot stress chains, including
  six Scramble, six Cross Multiply, six Cross Morph, six Bridge, two Freeze plus
  four Scramble, and mixed chains. Every job completes within 64 slices and every
  slice stays within its charged work budget.
- An independent slow peak-walk oracle checks the linear map against all 6,561
  eight-bin spectra with magnitudes 0, 1 and 2, plus long slopes, valleys and
  plateaus at the maximum spectrum size.
- Actual `RtAudioWorker` output and Float32 WAV export are compared sample for
  sample, including tails, at 44.1, 48 and 96 kHz. Two stereo nodes exercise all
  expander types and reciprocal delayed ACT/MASK feedback after project reload.
  Lane-return, AUX and legacy source-tap behavior are checked separately.

## Timing and resource measurements

The reproducible [probe and instructions](../tools/modular-runtime-probe/README.md)
cover the isolated graph, the native synthesis path, and an opt-in headless test
of the actual `RtAudioWorker::render_output` callback body. The latter includes
command draining, transport, six active instruments, graph processing, the mixer,
effects, scopes and telemetry. It excludes the CPAL/backend call, physical device,
MIDI input, capture and optional shader CV outputs. It is not an Android device
measurement.

The graph/native probe instruments allocations, deallocations and reallocations
around installation, reinstalls, resets and rendering. The callback-body timing
test intentionally does not replace the application's global allocator; its heap
counts are marked unmeasured. Measurements run on a shared VM, so preemption
appears in maxima and over-budget counts, including the disabled-graph control.
Percentiles and those controls must be considered alongside maxima.

The final [measurement report and raw logs](../tools/modular-runtime-probe/results/2026-12-04/README.md)
record a shared AMD EPYC 9V45 VM, Rust/Cargo 1.100.1, release builds, three runs,
96,000 measured frames per case and 8,192 warmup frames. The baseline is pristine
`e397ba8` plus the identical measurement harness. Source hashes identify the
final shared-table implementation rather than an earlier, cleaner timing run.

For the actual callback body with six active lanes and two stereo 4096-point
nodes, each using two Freeze processors, Scramble and Bridge:

| Buffer at 48 kHz | Time budget | Median run p99, before → after | Over-budget blocks, before → after |
| --- | ---: | ---: | ---: |
| 64 frames | 1.333 ms | 1.545 → 1.057 ms | 266 → 4 of 4,500 |
| 128 frames | 2.667 ms | 1.771 → 1.206 ms | 12 → 0 of 2,250 |
| 256 frames | 5.333 ms | 1.721 → 1.433 ms | 0 → 0 of 1,125 |

The final observed maxima were 1.615, 2.309 and 1.626 ms respectively. The disabled
graph control also recorded an isolated 64-frame overrun. Scheduler tracing was
not collected, so the cause of each remaining outlier cannot be assigned.

**The heavy configuration still exceeds the 96 kHz / 64-frame budget regularly.**
That budget is 0.667 ms; its final p99 was 1.025 ms, with 287 of 4,500 blocks over
budget. At 128 and 256 frames the final p99 values were 1.144 and 1.594 ms, with
10 of 2,250 and 2 of 1,125 blocks over budget. Those are after-only capacity checks,
not matched improvement claims. These finite runs do not establish a universally
safe FFT size, buffer size, or Android configuration.

An additional 48 kHz pass measures the first FFT jobs and Freeze captures by
reducing warmup to one block. It retained occasional overruns (2, 4 and 0 at
64/128/256 frames); its raw log and maxima are included in the measurement report.

Every instrumented graph/native operation reported zero allocations,
deallocations and reallocations. Each mono row is 316,112 bytes; four rows plus
PatchState occupy 1,435,832 bytes, with a separate shared 16,384-byte read-only FFT
table. Both debug and release direct setup passed on a 2 MiB test stack, and the
callback measurements used a 2 MiB rendering stack. The application retains its
existing 16 MiB setup helper. The report preserves an intermediate per-row-table
stack failure and the final passing checks that verify its correction.

## Final local gates

All four repository gates passed without compiler warnings on the final shared-
table source: core and DSP `--no-default-features` checks, the full workspace
`--all-targets` build, and workspace tests. **882 tests passed, none failed, and
three were ignored** in the ordinary test run. The ignored callback timing probe
was run explicitly for the measurements above; the other two ignores are the
pre-existing GPU-adapter test and OTIS NaN-frequency test. The two Python ByteBus
reference suites also passed all 13 tests. Platform CI results are recorded on
the follow-up PR so they remain tied to its exact published commit.
