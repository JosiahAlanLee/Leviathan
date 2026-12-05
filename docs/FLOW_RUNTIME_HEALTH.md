# Audio render health and compiled patch inputs

The Audio status menu now shows measurements from completed native audio render
calls. It reports the configured stream sample rate, the number of complete
frames actually supplied in the most recent callback, their nominal frame budget
in milliseconds, the last and largest elapsed render durations, and cumulative
**render-budget misses** for the stream. A miss means that elapsed render time
exceeded `frames / sample_rate`; it is not an OS xrun report.

The timer covers the render call, including command application and writing the
device buffer. Wall time includes any preemption during that call. It does not
measure device buffering, callback arrival lateness, or end-to-end latency. The
peak and counters start with a new audio worker and continue across transport
starts, stops, and project changes. They are bounded integer fields owned by the
audio worker, with saturating counters. The callback adds no heap allocation,
lock, logging, or file I/O for these measurements.

The existing ordered audio-to-UI ring transports a copy of the statistics. A
snapshot made while rendering contains the previous completed callback; the
first callback may therefore report that no render has completed yet. A full
telemetry ring postpones display updates, while the worker keeps the cumulative
counts and peak. The UI makes no promise that every callback is displayed.

## Patch input routing

Installing a validated patch now builds a fixed-capacity connection table for
node input ports. Each input has a range of connections in original cable order.
Node-to-node connections store the resolved source index and the compiled
previous-frame flag. Direct tracker gate connections also build a lane mask for
note-retrigger events.

The sample loop reads these ranges instead of searching all graph cables and
resolving stable node IDs for every node input. Audio and CV fan-in retain their
original floating-point addition order. Left and right audio stay independent.
Gate and ByteBus inputs still obey the graph's single-writer validation; a
connected zero word, absent carrier, held clock, and unclocked carrier remain
distinct. Delayed feedback reads the previous frame exactly as before.

Every successful graph install rebuilds the table, including node reorder,
rewiring, deletion, module/preset replacement, and bypass changes. A rejected
install leaves both graph and table intact. Disabling a graph clears the table;
reenabling rebuilds it. Existing stable-ID processor ownership, warm spectral
state, transport reset, module algorithms, right-rail routing, and output gain
are unchanged.

This is a bounded-work change, not a measured speedup claim. It does not change
the device buffer size, callback cadence, synthesis algorithms, or audio/video
resolution.

## Regression coverage

DSP tests retain the previous scan-based connection selection as a test-only
oracle. They compare exact output bits, stereo lane returns, node audio/CV/gates,
clocked ByteBus carriers, and next-frame voice overrides against the compiled
route. Cases cover non-associative audio/CV fan-in, connected zeros, reordered
nodes and cables, direct-gate rewiring, deletion, bypass, disable/re-enable,
rejected installation, preset replacement, and all seven runnable factory
presets with delayed feedback active.

The NLC CMOS factory graph is excluded from rendering comparisons because the
existing runtime rejects its external-audio connection to PVX. This change
preserves that validation policy.

Application tests use deterministic durations to check per-block budgets,
cumulative peaks and miss counts, and rendered status labels. A real worker test
checks observed complete-frame counts, last-completed-block publication, and
continued statistics accumulation when telemetry is full. These tests do not
claim a real-time deadline guarantee on any host.

## Combined validation

The complete five-part series passed both core/DSP no-default-features checks,
the all-targets workspace build and the full workspace tests offline, with zero
compiler warnings. The Rust suite reported 1,049 passed, zero failed and four
ignored tests. The two Python ByteBus suites passed all 13 tests.

The ignored tests are the manual callback wall-clock probe, the adapter-required
wgpu probe, and two existing regressions for non-finite ANS and OTIS inputs. The
wgpu probe was additionally run explicitly in release mode on Mesa Vulkan during
the efficiency change and passed. The other three were not executed by this
validation pass.

## Native verification

The release application was run in its native Linux window using Xvfb, Mesa
Vulkan and CPAL through PulseAudio. The Audio status menu updated during both
playback and paused transport. It displayed the actual 44,100 Hz stream and
170-frame callbacks, with the corresponding 3.855 ms frame budget. Completed
callback and miss counts continued increasing, and the peak survived pausing.
The existing CPAL label had described the 256-frame buffer request as actual
blocks; it now explicitly labels that value as requested, separately from the
observed callback size.

The host recorded nonzero render-budget misses. These shared-host software-audio
measurements verify the display and cumulative statistics; they are not a
physical-device latency test, a deadline guarantee, or a before/after speed
benchmark. The release build passed with zero compiler warnings.
