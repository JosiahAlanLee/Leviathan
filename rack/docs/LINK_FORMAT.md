# Shared memory layout, version 2

Leviathan (`crates/leviathan-app/src/rack_link.rs`) and the Rack module (`rack/src/Link.hpp`) map the same file. The module creates it with permissions for the current user only; neither side deletes or resizes it.

The file is `leviathan-rack-2.link` in the first of `XDG_RUNTIME_DIR`, `TMPDIR` and `HOME` that is set, or in the temporary folder on Windows. `LEVIATHAN_RACK_LINK` names another path, and must be set for both programs. When upgrading from version 1, rebuild both ends and use a fresh path if overriding the default.

Everything is little-endian 32-bit words, except the two 64-bit frame counts. Floats are IEEE single precision. Each word has one writer at a time and is read and written atomically.

| Word | Written by | Meaning |
|---:|---|---|
| 0 | module | `LVRK` |
| 1 | module | Version, 2 |
| 4 | Leviathan | Session: a new nonzero number for each link, 0 when free |
| 5, 6 | Leviathan | Sample rate, block length |
| 8 | module | The module that owns the return ring |
| 9, 10 | module | Sample rate, block length |
| 11, 12 | module | Counts of PLAY and RESET presses |
| 13 | module | Options: bit 8 silences Leviathan's own output |
| 14 | module | Microseconds Leviathan's own output waits, up to 250000 |
| 32–33 | Leviathan | Frames written to the output ring |
| 48–49 | module | Frames written to the return ring |
| 64 | Leviathan | Output ring: 8192 frames of 44 words |
| 360512 | module | Return ring of 8192 frames of 12 words |

Frame *n* lives at *n* mod 8192. A writer fills a frame, then publishes the new count with release ordering; a reader loads the count with acquire ordering. A count that stops moving means the other side has gone, whatever the session word says.

Before each frame a writer checks that the session (or owner) is still its own, and it publishes by compare-and-exchange. A program that stalled long enough to lose the link finds out before it can disturb the new writer. The module drops queued frames when the session changes.

On a session change, Rack silences the old audio, gates and triggers until the new count advances and the buffer refills. When plugins in Leviathan delay the audio, the score in words 18–43 is delayed by the same number of samples. Resetting the audio delay lines discards the corresponding queued score.

**Output frame**

| Word | Meaning |
|---:|---|
| 0, 1 | Mix, ±1 |
| 2–17 | Lanes 1–8, left and right, ±1 |
| 18–25 | Pitch in volts, C4 = 0 |
| 26–33 | Velocity in volts, 0–10 |
| 34, 35, 36 | Z, Roll and Feedback in volts |
| 37 | Beat, 16.16 fixed point, wrapping |
| 38 | Flags: 0–7 gates, 8–15 note restarts, 16 run, 17 reset, 18 bus clock, 24–31 bus word |
| 39 | Tempo |
| 40 | Pattern in the high half, row in the low half |
| 41 | One lane's sound locks: bits 0–7 which of the eight are set, 16–18 lane, 31 valid. Consecutive frames carry consecutive lanes, so a note's locks are at most seven frames after its gate |
| 42, 43 | That lane's eight values, 0–127, one per byte, first in the lowest |

**Return frame**

| Word | Meaning |
|---:|---|
| 0, 1 | Audio, ±1 |
| 2–5 | CV 1–4, 0–1 |
| 6 | Flags: 0–3 CV patched, 4 audio patched, 5 bus word valid, 24–31 bus word |
| 7 | Bits 0–3 lane for the audio (1–8), 4–7 use of the bus word: 0 none, 1 mutes and FILL, 2 mutes, 3 ByteBus voices |
| 8–11 | Destination of each CV at capture time. Kind (1 performance, 2 voice, 3 mixer) in bits 24–31, lane in 16–23, control ID in 0–15 |
