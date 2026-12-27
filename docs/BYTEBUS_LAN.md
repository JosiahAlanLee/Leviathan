# ByteBus LAN v1 (state transport)

A separate protocol from SoundLink, MIDI clock and the nine-conductor physical ByteBus. One local transmitter and one subscribed remote stream per endpoint; use the optional relay for fan-out and explicit routing. IPv4 UDP on a trusted, private studio LAN only. No authentication, encryption, discovery, Internet routing, patch transfers, remote transport commands or audio streaming. Disabled by default. No audio thread may open, close, read or write a socket.

## Shared endpoint

The [core endpoint](../crates/leviathan-core/src/bytebus_lan.rs) implements the wire formats, pacing, receive lease and health replies without a heap or sockets. Each adapter supplies a monotonic clock and filters the source IPv4 address and port before passing a datagram to the endpoint. The receiver remembers the last 64 retired sessions.

The [desktop adapter](../crates/leviathan-app/src/bytebus_lan.rs) uses UDP on the UI thread. The experimental [Leviathan Media Router](https://github.com/JosiahAlanLee/leviathan_media_router) uses [Arr-net](https://github.com/JosiahAlanLee/arr_net) in UEFI. Its demo publishes the local register on stream 1 and takes a held word on stream 3 for synthesis. The QEMU test peer runs on an isolated socket pair.

## Wire contract

Exactly 40 bytes, little endian (no native struct layout):

| Offset | Size | Meaning |
| --- | ---: | --- |
| 0 | 4 | ASCII BBL1 |
| 4 | 1 | 0 disconnected, 1 valid |
| 5 | 1 | unsigned word 0–255 (must be 0 if disconnected) |
| 6 | 2 | nonzero stream ID |
| 8 | 8 | nonzero sender session ID (random per enable) |
| 16 | 8 | nonzero monotonically increasing datagram sequence |
| 24 | 8 | monotonically increasing local publication count (0 if unsupported) |
| 32 | 8 | monotonic elapsed microseconds since enabling |

All 64-bit fields are limited to 0..2^63-1. Sequence and session cannot be zero. Publication count and timestamp can be zero. Invalid fields or noncanonical lengths are rejected. Stream IDs are manually assigned (e.g. 1 tracker, 2 Gorgon, 3 Droid); never treat stream number as a global device identity. Valid zero is not disconnection.

Publish local state at most every 40 ms (25 Hz nominal); repeat the current word in heartbeats even when unchanged. Publication count is a cumulative diagnostic, **not** a clock event. Repeated local acquisitions increment it even for identical words. A count jump reveals skipped acquisitions but cannot reconstruct their intermediate values. Droid register snapshots report count zero. Sender elapsed time is not synchronized and must not be used to schedule against the receiver clock.

Accept only configured IPv4 address AND UDP source port AND subscribed stream. Reject reordered/duplicate sequence, backwards counter or sender timestamp. A new session may replace the previous one only after 750 ms without an accepted packet. Retain current session/sequence high water even during timeout; a stale duplicate cannot renew a lease. A valid disconnected packet clears input immediately. No accepted state for 750 ms means disconnected. New valid state replaces current state; do not manufacture edges. A restarted peer may take up to 750 ms to reacquire. Session switching is not authentication or a complete anti-replay mechanism.

## First adapters

- Leviathan: ByteBus LAN controls next to SoundLink. Explicit Start/Stop; choose bind and peer addresses (e.g. loopback 127.0.0.1:9489 and 127.0.0.1:9488), TX and RX stream. The live tracker publishes the raw local word while running; exact audio-thread rising-edge count is included in telemetry. Receive opt-in feeds the held remote word into the existing synthesis ByteBus input; local register clocks and reset semantics are unchanged. With no valid remote word it uses the ordinary local source. Audio thread expires a receive lease independently. Local publisher never directly republishes the received word. Offline clock mode does not publish. Exports remain local and do not capture live network input. UI polling is control-rate, not a real-time transport.
- Gorgon adapter: publishes its local BUS OUT word and publication count; optional remote state as unclocked BUS IN only when no physical BUS IN cable is patched. V3 mute/FILL mapping remains unchanged; expired network input disconnects. See Gorgon implementation.
- Droid adapter: publishes a selected local register snapshot; explicit session-only option feeds remote state to a Venom coupling source. Local register clock stays local. See Droid implementation.

## Three-machine example

Run the Python reference relay on the wired PC using a JSON file:
```json
{"bind":"192.168.1.10:9488","routes":[
 {"from":"192.168.1.10:9489","stream":1,"to":["192.168.1.20:9489"]},
 {"from":"192.168.1.20:9489","stream":2,"to":["192.168.1.30:9489"]},
 {"from":"192.168.1.30:9489","stream":3,"to":["192.168.1.10:9489"]}
]}
```
Set each app's peer to the relay address and its bind to its own IP:9489, with RX streams 3, 1 and 2 respectively. Substitute actual addresses; use private IPv4 or loopback only. Open the specified UDP ports on the studio LAN firewall; do not port forward. The relay uses a fixed allowlist, no discovery or rebroadcast and does not interpret musical data. Do not configure two relay inputs to the same destination/stream or a route to its own bind/source. Run `python3 tools/bytebus_lan.py relay routes.json`. Use `python3 tools/bytebus_lan.py --help` for a test sender/monitor. All machines can run without the relay when configured as direct peers. A single inbound stream is the v1 limit.

## Later waves

Bounded per-publication event queues and explicit overflow policy; clock offset estimation and jitter buffering; independently scheduled trigger and reset events; multiple named streams per node; opt-in authenticated pairing, reliable configuration, OSC gateway, and loss/latency diagnostics. No claim of sample-accurate LAN clocks in this wave.
