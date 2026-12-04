# ByteBus Studio control plane v1 (BBC1)

Studio is the independent studio control plane: topology and routing authority,
relay observations and client health. The existing BBL1 state transport and local
synthesis clocks are unchanged. The patch matrix is still applied through the
validated session JSON and atomic save. No network command receiver, remote
transport, patch transfer, discovery, authentication or sample-accurate clocks
are introduced in this version.

## Deployment

Run `python3 tools/bytebus_studio.py session.json` on the wired studio host,
as before. Use the Studio control plane button in Leviathan. Set each client
to the same relay endpoint and its own configured TX/RX stream and local bind.
Explicitly enable LAN at each endpoint. The upgraded relay polls live clients once per second with a 40-byte BBQ1
probe. Upgraded clients reply with BBC1 health, at most once per second, from
the same configured source socket. Without a matching probe, they send no
health datagrams. This is best effort; it does not open another port. Legacy
clients ignore the probe and legacy direct peers/relays receive no BBC1 health.
No health packets are forwarded or used as modulation. No audio thread sockets.

Use only on the trusted private LAN, not the Internet. Health contains
application timing and connectivity information. Stopping LAN stops reporting.

## BBQ1 probe

Exactly 40 bytes: ASCII BBQ1 at offsets 0–3, zero at offsets 4–5,
little-endian BBL1 client TX stream at 6–7, matching client session ID
at 8–15, zero at 16–39. The relay sends only for a live BBL1 session.
Clients validate the configured peer, exact size, stream, session and reserved
bytes. This is a health solicitation, not a control command or authentication.
A client may coalesce probes while rate limited. No response without a probe.

## BBC1 wire contract

Exactly 64 bytes, little-endian; no native struct layout.

| Offset | Size | Meaning |
| --- | --- | --- |
| 0 | 4 | ASCII BBC1 |
| 4 | 1 | Client kind: 1 Leviathan, 2 Gorgon, 3 Leviathan Droid |
| 5 | 1 | Flags: bit 0 receive selected, bit 1 inbound valid word; others zero |
| 6 | 2 | BBL1 TX stream |
| 8 | 8 | Same session ID as outgoing BBL1 |
| 16 | 8 | Independent health sequence, starts at 1 |
| 24 | 8 | Elapsed local microseconds since LAN enable |
| 32 | 8 | Count of accepted incoming BBL1 frames since enable, including disconnected states |
| 40 | 8 | Audio callbacks, or all ones if unavailable |
| 48 | 8 | Audio deadline misses, or all ones if unavailable |
| 56 | 4 | Audio xruns, or all ones if unavailable |
| 60 | 4 | Callback load p99 in permille (histogram upper bin, 0–4000), or all ones if unavailable |

Session/sequence nonzero; session, sequence, elapsed and received count <=
2^63-1. Available 64-bit audio counters also <= 2^63-1. Audio counters are
snapshots and may reset when the audio stream is restarted; they are not
LAN-session counters. Unavailable and histogram overflow are not zero.
Droid's receive-selected bit covers internal or Venom alias selection.
The remote-valid bit refers to LAN worker receipt, not confirmation that an
audio-thread mailbox or physical interface consumed it.

Accept only a configured source IP, port and TX stream, matching the currently
accepted BBL1 session with BBL1 receipt age under 750 ms. Reject duplicate,
reordered or backwards health sequence/uptime/received count in that session.
A health frame arriving before its state frame may be discarded; retry occurs
at the next probe. Health is fresh for 3 seconds from accepted receipt;
status exposes its own age independently from the 750 ms musical state lease.
A newly accepted BBL1 session hides prior health. No health report extends
the BBL1 lease, changes routes, generates edges or authorizes an action.
Source validation is not cryptographic authentication.

## Inspector

Relay packet statistics retain their existing meanings. BBC1 adds client kind,
health age, LAN uptime, receive selection and validity, inbound acceptance
count, audio counters when supported. Currently Droid supplies existing native
callback timing/xrun counters; tracker and Gorgon report unavailable for
audio metrics. Droid samples its native API off the audio callback; snapshots
are approximate and can span audio stream restarts.

Linux relay hosts also report kernel pressure stall information (PSI)
from /proc/pressure/{cpu,memory,io}: the "some" avg10 percentages,
sampled once per second in the independent relay process. These are
system-wide relay-host metrics, not remote node metrics, per-thread
scheduling latency or audio load. Missing kernel support is unavailable.
Status JSON version 1 remains additive; old UIs ignore new fields.

## Validation / next stages

Run existing Python relay tests, tracker Rust tests, Gorgon LAN tests and
Droid Java LAN tests, then exercise mixed-version peers on a real LAN.
Check audio callback behavior and wireless contention before release.
The next stage is per-node OS telemetry (Droid's existing Perfetto/trace
support is a starting point), explicit authenticated command/ack protocol
with local opt-in, and independent timestamped event transport. Do not add
transport commands to BBL1 or BBC1.
