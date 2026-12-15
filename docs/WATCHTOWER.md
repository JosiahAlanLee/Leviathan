# Enochian Watchtower

The four lookup banks are Air, Water, Earth and Fire, in that order. Cells follow the [Celestial Archive full Great Table](https://www.enochia.io/watchtowers) in its Golden Dawn view, read in Latin letters from the upper left of each quadrant. Omit the dividing cross. Each quadrant has 13 rows of 12 cells. Other witnesses differ. The arithmetic, addressing and Dream loop below are musical design choices.

## As a ByteBus lookup

Patch an 8-bit word into WORD. LETTER returns a ByteBus word with A = 0 through Z = 25. It passes through the source clock mode. Address in row-major order using (word + offset) modulo 156, adding before wrapping. Offset runs from 0 through 155. At offset zero the first 100 cells have two possible input words and the remaining 56 have one. The same behavior rotates with the offset. A disconnected input carries no useful letter.

## As a feedback instrument

Patch Namagiri V/oct into SEED and a rising edge into CLOCK. CLOCK defaults to the ninth bus channel. The first 16 edges capture and play the source in semitones, limited to ±5 V around MIDI 60. The instrument holds that pitch table until RESET. Clock notes intentionally, since a held pitch counts as a note. RESET wins on simultaneous edges. The next rising clock starts fresh.

1. Dream computes its answer to the last phrase, one note per edge.
2. Each answer note's MIDI number becomes a word for the selected table and offset.
3. The low four bits of the letter ordinal address the frozen 16-note seed. That pitch goes to LOOP CV and into a second Dream memory.
4. Swap the two memories after 16 notes. The next generation now depends on the entire previous one.

ADDR gives the capture index during the seed and the full letter ordinal thereafter. START pulses for one sample at the first step of every phrase. The external WORD → LETTER path is independent of the internal loop. No external circular cable or audio-rate allocation is required. Changing a bank or offset takes effect on the next lookup. Reset after changing controls for a fresh comparison. Captured notes and loop state are transient.

## Reference experiment

Seed MIDI notes are 54 58 53 53 51 50 47 48 49 49 49 49 49 49 49 49. This uses Namagiri radius 0.964, angle 0.377 turns, depth 16, root 45, span 24, threshold 0, starting at step one. Exact ordered pitch phrases are compared, counting the seed as generation zero. Each entry gives the first generation of the cycle and its period in phrases.

| Bank | Offset 0 | Offset 11 |
|---|---:|---:|
| Air | 3 / 1 | 4 / 4 |
| Water | 3 / 2 | 17 / 12 |
| Earth | 3 / 2 | 3 / 1 |
| Fire | 2 / 2 | 357 / 10 |

The direct Dream-to-Namagiri MIDI word control enters a period-two cycle at generation 15. These results depend on capture alignment, seed, spelling and encoding. Starting live capture a step later changes the experiment.

## Patch Studio

Choose Namagiri → Watchtower Dream → Kamea. Select a bank and offset in Watchtower's inspector. The preset starts at Air 0. Try Fire 11 and restart transport. Yarrow and Namagiri continue to modulate the oscillator independently.

For a timing-controlled render, run the following from the repository root. The example fixes the oscillator settings and checks the internal feedback path against explicit Namagiri ByteBus addressing at each generation up to the first repeat.

    cargo run --release -q -p leviathan-dsp --example watchtower > watchtower.f32 2> phrases.log

Stereo 48 kHz float32 little-endian. Each phrase lasts 4.5 seconds at 106⅔ BPM. The first five 27-second sections are direct, Air, Water, Earth, Fire at zero offset. The next three are Air, Water, Earth at offset 11. The remaining 180 seconds are Fire at offset 11. The log reports table number (4 for direct), offset, generation and note array. Cycle lines give table, offset, first generation and period.
