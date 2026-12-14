# ByteBus USB v1 draft

A reference protocol for sampling one or two four-bit modules over USB MIDI.
The simulator runs entirely on the host. It opens no ports, changes no audio
routing, and requires no firmware flash. The target is Phazerville T40.
Physical jack assignments, input ranges and timing are still bench decisions.

## Try it

From the workspace root, run any of these commands.

```sh
cargo run -p leviathan-core --example bytebus_usb -- --low 0 1 3 7 F
cargo run -p leviathan-core --example bytebus_usb -- --trace 00 A5 A5 FF
cargo run -p leviathan-core --example bytebus_usb -- --miss 31 42 53 53
cargo test -p leviathan-core bytebus_usb
```

Arguments are hex words. Each output row gives epoch / sequence, hex and binary.
The first example models one Nibbler addressing a 16-entry voicing bank. The
second prints the actual MIDI bytes and shows that A5 publishes twice. The
third removes the HIGH capture edge on the second pass. The host holds 31,
publishes nothing for 42, starts a fresh epoch and publishes 53 twice.
The times in the example are synthetic ticks, not USB latency measurements.

## Capture contract

Assign one port pair per physical device and bind its role explicitly. Never
infer LOW/HIGH from enumeration order. A matching reply with a wrong role
faults the request. Use a separate stream decoder per input. LOW is required,
HIGH is optional only in explicitly selected single-module mode.

1. The host chooses a fresh, strictly increasing nonzero epoch. Sequence starts
   at zero. Before a desired edge, send **ARM** with the same ticket (epoch,
   sequence) to each participating device. Allow one outstanding ticket.
2. Each device reserves one capture, then returns **READY**. A newer epoch at
   sequence zero replaces an abandoned request. Within an epoch, accept only
   the next consecutive sequence once the previous strobe has been consumed.
3. After all READYs the host sends **FIRE** once, to LOW. This permits one
   shared capture strobe. Musical clock generation stays local to the module.
   FIRE should arrive ahead of the intended clock edge. Do not drive the
   Nibbler clock directly from USB packet arrival.
4. LOW advances the selected hardware clocks, allows the logic to settle and
   generates one physical strobe seen by both modules. Each latches the four
   input levels in significance order 1, 2, 4, 8 plus its carry level, disarms,
   then queues **SAMPLE** for USB transmission outside the interrupt.
5. The host accepts matching samples in either order. Publish exactly once
   when complete. The word is `low | (high << 4)`. LOW alone yields 0–15.
   The event carry mask uses bits 0 and 1 for LOW and HIGH respectively.
   Carry is sampled level information. Do not replay a held carry or assume
   that a pulse between strobes will be captured.

Scheduled FILL, voicing recall, and other musical actions are future host
mappings. This protocol does not change ByteBus LAN, MIDI clock, or transport.
In particular, data value zero is valid and a publication is independent of
whether the value changed.

## Wire format

One fixed 16-byte MIDI 1.0 SysEx message, after USB-MIDI unpacking. All
offsets are zero based. The experimental 7D namespace is for development.
The BB signature is separate from Phazerville's 7D 62 preset header.

| Offset | Bytes | Meaning |
| --- | --- | --- |
| 0–4 | F0 7D 42 42 01 | Start, development ID, ASCII BB, version 1 |
| 5 | 01 / 02 / 03 / 04 | ARM / READY / FIRE / SAMPLE |
| 6 | 00 / 01 | LOW / HIGH. FIRE is LOW only |
| 7–9 | 3 × 7 bits | Epoch, least significant group first, 1–2097151 |
| 10–12 | 3 × 7 bits | Sequence, same encoding, 0–2097151 |
| 13 | 7 bits | SAMPLE bits 0–3 data, 4 carry, 5 overflow, 6 sync lost. Zero for other kinds |
| 14 | 7 bits | Negative sum of bytes 1–13 modulo 128 |
| 15 | F7 | End |

Example pair for epoch 1, sequence 42, word A5, LOW carry set, HIGH clear.

```text
F0 7D 42 42 01 04 00 01 00 00 2A 00 00 15 3A F7
F0 7D 42 42 01 04 01 01 00 00 2A 00 00 0A 44 F7
```

Real-time bytes F8–FF can interleave at any position. Pass them to transport
separately and exclude them from length and checksum. A new F0 restarts
framing. Discard malformed, truncated, oversized and foreign frames. The
checksum detects simple corruption. It provides no authentication.

## Failure and recovery

- Poll the monotonic deadline even in silence. Use the same units for arm,
  poll and receive. Leave enough time before the next hardware cycle to
  cancel an outstanding request. No automatic retry of FIRE.
- Ignore exact duplicates and stale or unrelated tickets. A conflicting
  duplicate before completion, early sample, wrong role, overflow, sync loss
  or deadline expiry faults the session. Keep the last complete word without
  publishing a new event. Disconnect clears it immediately. Never silently
  downgrade a pair into LOW-only mode.
- On timeout, reset, disconnect or seek, quiesce strobe generation, cancel
  scheduled pulses, disarm both modules, drain old traffic and reset decoders.
  Begin a higher epoch. Never wrap sequence into the same epoch. The host must
  preserve the epoch high-water mark across restarts or reset both endpoints
  and drain the ports before reusing IDs.
- The shared wire is essential. Ticket matching handles a missed strobe but
  cannot detect every spurious physical edge. An unrelated edge on HIGH while
  armed can capture the wrong instant under the correct ticket. USB round-trip
  time also limits the achievable capture rate. Benchmark before using on stage.

## Bench sequence

Start with LOW only. Walk 1, 2, 4, 8 and check the display and host agree.
Test zero, fifteen and repeated values, then reconnect. Add HIGH on the same
strobe and check 0F, F0, 55 and AA. Unplug the strobe from HIGH for one cycle
and verify the fault and recovery. Measure clock-to-stable-data delay, skew
between the two captures, and worst-case host turnaround under visual load.
Repeat with the BTMX switching logic and the BTFLD processing a slow ramp.
Its asynchronous bit transitions may need extra settling or a held input.
Choose pulse width and capture delay from these measurements.

The reference [codec](../crates/leviathan-core/src/bytebus_usb.rs),
[endpoint](../crates/leviathan-core/src/bytebus_usb/endpoint.rs) and
[receiver](../crates/leviathan-core/src/bytebus_usb/receiver.rs) use fixed
storage and no platform I/O. The [simulator](../crates/leviathan-core/examples/bytebus_usb.rs)
is a host-side example. Firmware and actual USB device selection are separate work.
