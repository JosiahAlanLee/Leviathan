# Sigil Reader

A clocked reader for four paired name paths on the Air tablet. The name refers to the ordered walk through cells. It does not trace the separate seals of the 91 Parts of the Earth. The paths follow the [Air quadrant of the Great Table](https://www.enochia.io/watchtowers) already in Watchtower and the [four-letter and three-letter readings](https://www.enochian.org/pages/enochian/how-to-derive-names-great-table). The signal mapping is a composition rule.

## Path coordinates

CELL emits zero-based Air indices in row-major order. Reserve 156 through 160 for E X A R P. On rows 3–6 (counting from one), the four-letter paths take columns 1, 2, 4 and 5. The paired three-letter paths take a prefix and columns 1 and 2.

| Path | Cells | Paired path | Cells |
|---|---|---|---|
| CZNS | 24 25 27 28 | XCZ | 157 24 25 |
| TOTT | 36 37 39 40 | ATO | 158 36 37 |
| SIAS | 48 49 51 52 | RSI | 159 48 49 |
| FMND | 60 61 63 64 | PFM | 160 60 61 |

## Patching

CLOCK accepts rising edges and defaults to the ninth channel of WORD. Each edge advances the path once. REVERSE reads the path end first. RESET clears memory and wins over a simultaneous clock. The next edge starts at the first point. Mode changes keep phase. START pulses mark the first note of each 16-step phrase.

For standalone use, LETTER returns A = 0 through Z = 25. SUM adds that ordinal to the sampled WORD modulo 256. These outputs and CELL are clocked ByteBus words. You can patch them without recording pitch.

For feedback, connect Namagiri V/oct to SEED. The first 16 clocks play and capture a semitone-quantized table as in [Watchtower](WATCHTOWER.md). On each later edge, add the current letter to Dream's answer MIDI note modulo 256. ADDR emits this sum, and its low nibble selects a captured pitch for LOOP CV. During capture ADDR emits the seed index. Two Dream memories alternate, so the output of each complete phrase feeds the next. External WORD data affect SUM alone.

The path runs during capture too. After 16 clocks a four-letter path starts over while a three-letter path enters its second letter. The first two feedback steps therefore visit the same two cells in each pair. Pitches can diverge on the third step. All memory is transient.

## Reference

Using the exact Watchtower seed, forward direction and generation zero for capture, the state is the ordered 16 pitches plus path phase. The first repeating state for CZNS starts at generation 5 with period 3. XCZ has 10 and 6, TOTT has 49 and 4, and ATO has 15 and 126. Changing the capture alignment or seed can change these results. Three-letter periods are constrained to multiples of three because phase advances by one per phrase.

Choose Namagiri → Sigil Reader → Kamea in Patch Studio. Change paths in the inspector. Reset both Namagiri and the reader when comparing paths. For an exact controlled seed with fixed Jupiter settings run

    cargo run --release -q -p leviathan-dsp --example sigil > sigil.f32 2> sigil.log

This writes stereo 48 kHz little-endian float32. Four consecutive 108-second blocks play CZNS, XCZ, TOTT and ATO respectively. Each contains 24 generations of 4.5 seconds. The example checks each reader phrase against independent literal-name addressing through Namagiri and continues silently until it detects the repeat. The log records pitches and cycle boundaries.
