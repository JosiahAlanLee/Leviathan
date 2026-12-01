# ByteBus Studio — patch bay Wave 2

The first independent studio-session editor is hosted in Leviathan (button beside ByteBus LAN). It is not a musical project, and does not own Gorgon's clock, evaluator, physical cables or Droid's synth. No other app needs a protocol update: the relay speaks the existing 40-byte BBL1 format. Local operation continues if the relay or Leviathan is closed.

## Setup (desktop)

1. Open Studio patch bay. The default loopback session is a template only, with no connections. Set relay bind and each node's actual private IPv4:port, distinct from the relay and each other. TX and RX stream IDs are manually assigned. Save / apply to a path such as bytebus-studio.json.
2. Run independently in a terminal from Leviathan's repository:

   python3 tools/bytebus_studio.py bytebus-studio.json

   The default status file is bytebus-studio.json.status.json. Keep the process running even when the tracker closes. No daemon installation, autostart or Internet access. Python 3.10+ standard library only.
3. Copy each peer's settings from Topology. Set its bind, peer = relay, TX, and RX to those stable values; explicitly enable each peer's existing receive function as desired. Gorgon uses BYTEBUS_LAN_BIND, BYTEBUS_LAN_PEER, BYTEBUS_LAN_TX_STREAM and BYTEBUS_LAN_RX_STREAM environment variables before starting Rack. Droid Tools > ByteBus LAN. Leviathan's existing ByteBus LAN window. Use distinct ports on one machine. For separate machines, replace loopback addresses with each actual LAN IP. Open the chosen UDP ports only on trusted LAN interfaces.
4. In Matrix connect one source per destination, fan out to any number of destinations; clicking an occupied destination's other source replaces the route. Optional identity, invert, bitwise AND or XOR. Save / apply commits the validated graph to disk. Relay polls the file every 250 ms; invalid updates keep the previous graph. Changing relay bind requires explicit restart. A removed route sends absent on next tick if destination still exists; removed endpoints expire normally. No automatic transport or hardware commands.
5. Inspector shows live input and outgoing word, eight bits, recent receipt age, observed sequence gaps, rejected packets and local send errors. A status file older than 2 s is stale. These are relay observations, not end-to-end latency, delivery confirmation or actual remote patch status.

## Stable receive semantics

The original v1 relay forwards packets unchanged, so changing a source may require changing a receiver's stream and waiting for its session lease. The studio relay instead originates each destination's stable configured RX stream, with its own session and monotonic sequence, 25 Hz snapshots and publication count zero. It keeps the egress identity across route-only edits. Zero is valid, absent is explicit. Per-input Receiver rejects duplicates, reordering and invalid session changes. It does not send on behalf of the source or reconstruct clock events. Local input counters and addresses remain visible. A source that stops publishing becomes absent within its 750 ms lease plus a relay tick; destination's own lease handles relay loss. No mixing multiple writers; cycles are permitted with a visible warning, but necessarily delayed control loops. No sample-accurate scheduling. No authenticated pairing; use on trusted private LAN only.

The JSON format is versioned, with node IDs, endpoint, TX/RX streams, one route per destination, operation and mask. Sessions are separate from project files. UI does not start/stop the relay or configure remote devices. Status is a local file: the first GUI assumes the relay and Leviathan share a filesystem. Android GUI compiles where supported, but arbitrary desktop paths and status-file sharing have not been validated on Android. No network discovery, remote status of physical cables, slew, OSC, multiple streams per peer, or clock sync in this wave. Older direct peer and reference relay workflows remain intact.

Tests: python3 tools/test_bytebus_studio.py; cargo test -p leviathan-app bytebus_studio.
