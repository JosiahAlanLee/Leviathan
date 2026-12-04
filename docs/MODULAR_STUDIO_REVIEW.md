# Modular Studio integration review

Review date: 2026-12-04. Source baseline: `360486faef981e2782a31db3c11a7c78cbbc1604`.
The two attached bundles contain the same editor foundation. The combined archive
also contains the partial runtime patch. Both applied cleanly to a real checkout.
Review and executable testing used Rust/Cargo 1.100.1 on x86-64 Debian Linux.

## Original review disposition

The original review recommended keeping this integration as a **draft PR** while the admitted spectral
configurations are tested against the complete audio callback on target devices.
The measured FFT burst below is a concrete remaining performance gate. The
unsupported capture/input/Fan paths are explicitly rejected and are not presented
as completed features. Desktop window behavior and device audio audition also
remain to be exercised. PR #123 was subsequently merged at `e397ba8`.
The spectral scheduling and latency follow-up is documented in
[Séance processing and latency review](SEANCE_PROCESSING_REVIEW.md); the original
measurements below are retained as the baseline rather than rewritten.

## Findings corrected during review

| Finding | Correction and regression coverage |
| --- | --- |
| Lookup Density arithmetic could overflow `u8` for ordinary shape settings. | Widened arithmetic; exhaust all supported Density shapes and addresses in a debug test. |
| Finite extreme parameters could overflow floor conversion or create unbounded canvas work. | Safe no_std floor/conversion, declared parameter bounds, finite canvas coordinates, and visible-region grid drawing. |
| Additional Freeze expanders shared the second Freeze state; removal shifted ownership. | Enforce two Freeze processors, retain physical expander positions, and retain held spectra by position. |
| Séance tests constructed objects with invalid zeroed enum storage. | Safe constructors on an explicitly sized test stack. |
| Inspector Bypass changed a temporary copy without committing it. | Commit the edited node and test an actual egui click plus saved state. |
| A stopped connected tracker bus became absent, allowing Auto to start internally. | Hold the bus word and clock ownership with clock low; test pause and independent clocks. |
| Held tracker gates lost same-note attacks in K2000/PVX graph instruments. | Carry direct source retrigger events without adding an artificial gate gap. |
| A lane gate override inherited the destination's unrelated tracker retriggers. | Gate and onset ownership travel together through the one-sample override path. |
| Fan routed an all-zero mux and discarded demux outputs. | Reject execution until the graph ports and processor are properly integrated. |
| Lookup ignored nonzero Jump bit and generated DC with no address input. | Reject unavailable bit selections and return documented neutral outputs for an unconnected address. |
| Heavy/Pure Data export silently omitted the graph. | Reject enabled graphs and direct the user to native WAV export. |
| Rejected project loads could appear enabled after Reset removed the error. | Admit the restored UI graph before preparing its audio snapshot, retain disabled drafts, and preserve errors until a valid installation. |
| Scalar conversions and CRT stereo effects were not clear in the editor. | Label stereo averaging explicitly and disclose mono/crossfeed choices in the inspector. |

The app integration regressions verify bit-exact disabled/identity behavior with
legacy lane routing, live/WAV equality with an active DAC graph, graph-modified
lane stems, and preservation of the original tap consumed by a downstream lane.
These tests are specific evidence, not exhaustive proof of every module combination.

## Resource probe

The reproducible probe is `tools/modular-runtime-probe`. It uses `stats_alloc`
0.1.10 in a separate workspace and asserts zero allocations, deallocations, and
reallocations during graph installation, 20 reinstalls, 20 resets, and 96,000
frames for each measured configuration. It does not measure every application
command or the device driver callback.

| Object payload | Bytes |
| --- | ---: |
| PatchGraph | 1,996 |
| PatchState | 171,384 |
| One Séance row | 312,008 |
| Four rows plus PatchState | 1,419,416 (about 1.354 MiB) |
| Existing SynthRack | 260,000 |

This payload is preallocated even when the graph is inactive. It excludes allocator
metadata, command queues, and other app state. The 16 MiB setup stack belongs to a
temporary thread. Both debug and release standalone constructors completed on a
2 MiB setup stack; install/reset/step also completed on a 2 MiB worker stack in the
probe. Actual Android call depth and stack headroom remain unmeasured.

The following ranges are three optimized graph-only runs on a shared AMD EPYC
9V45 VM at 48 kHz. They include input preparation and output consumption and exclude
SynthRack, master/mixer, app command handling, and device I/O. Shared-VM scheduling
noise makes these observations unsuitable as hard worst-case execution bounds.

| Graph | Mean time per frame | Largest observed 128-frame block |
| --- | ---: | ---: |
| Direct stereo return | 26.7–27.9 ns | 106 µs |
| Genesis DAC → board → CRT | 214–223 ns | 264 µs |
| Séance feedback, FFT 2048 | 702–783 ns | 1,505 µs |
| Two stereo Séance nodes, FFT 4096, each with two Freeze processors, Scramble and Bridge | 2,084–2,096 ns | 2,501 µs |

A final rerun after the retrigger/load fixes retained the same payload sizes and
zero allocation counts; the largest heavy spectral block in that run was 2,272 µs.
The earlier larger observation remains relevant and is not replaced by the faster
run. The mean heavy spectral block was about 266–268 µs, which conceals the bursts.

At 48 kHz, a 128-frame callback has 2,666.7 µs. A graph-only observation of 2,500.6 µs
leaves about 166 µs for the rest of that callback. Spectral hops align across the
four rows and run synchronously. The app requests 256 frames where supported, but
can fall back to the device default. The result is therefore a reason to measure
complete callback deadlines, not a claim that every device will underrun.

## Remaining work

- Complete-callback timing and real device audition, especially Android and
  simultaneous spectral rows. Do not choose a supposed safe FFT cap from averages.
- Verify detached desktop window behavior on actual displays; headless egui tests
  cover state and interaction, not OS viewport integration.
- Decide/implement latency compensation when combining spectral and direct paths.
- Complete reference conformance for candidate ByteBusLab behavior.
- Complete capture generation ownership, live/export capture parity, full Fan
  ports, and the explicitly rejected input paths as later feature work.

Local and CI gate results are recorded in the PR description so they can be tied
to the submitted commit rather than to this preliminary source baseline.
