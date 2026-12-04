# SoundLink: opt-in GORGLNK2 v1

The LINK control still defaults to the existing 336-byte legacy UDP v2
encoder. With LINK disabled, select GORGLNK2 v1 to use the new wire family,
then enable LINK. Exactly one format is emitted on IPv4 loopback, port
9477 by default. The mode is session-local and resets to legacy on app
restart. This does not change the Rack expander layout or ByteBus.

The new packet follows [Gorgon #80](https://github.com/JosiahAlanLee/Gorgon/pull/80)
at commit 3b38ad35bbb400f6624a25947d0ac45d681b84e3. It validates machine
IDs, mask, normalized present controls, beat and CV; absent slots become
positive zero. Alternate evaluator CV conventions can be converted using
the explicit pitch-zero and high-voltage arguments of the encoder; the
current app uses EngineConfig defaults (C4=0 V, 10 V high). If those
become configurable, pass the actual producing evaluator's configuration
at emission. Invalid present values cause the frame to be dropped and a
visible LINK error rather than silently clamped.

This is a best-effort state publication, not timestamped musical event
transport. The existing UI/telemetry publication cadence remains;
continuous-gate retriggers and pulses between snapshots may be lost.
Machine mapping and program selection remain receiver-side policy.
No extra network activity is introduced in the audio callback.

The companion Gorgon loopback receiver is diagnostic and prints observed
edges, not audio. Cross-app listening, Rack forwarding and machine
mapping are separate work. Tests compare a constructed positive packet
with the pinned Gorgon fixture, verify 5 V/C3 conversion, reject invalid
controls, and check one-mode loopback emission. Existing legacy UDP tests
remain unchanged. No production receiver or clock changes in this PR.
