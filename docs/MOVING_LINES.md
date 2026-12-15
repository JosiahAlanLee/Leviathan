# Moving Lines

Namagiri supplies pitch and a changing timbre. Each wrap clocks Yarrow, whose two six-bit words set Kamea’s starting and ending spectra. As Namagiri settles, Delta falls and Kamea approaches the second spectrum. Delta can rise again before the next wrap.

## Yarrow

Cast advances on a rising edge. Reset wins over a simultaneous clock. Initialization, reset and changes to seed, mode or distribution publish the first pair again. Save the seed and settings for replay from the start. The running generator position and audio phase are transient. For cross-host replay use seeds 0–65535. Seed 42 with yarrow weights starts at 21 → 12 with change mask 25.

Each cast supplies Present, Future and their XOR on separate clocked ByteBuses. Bit 0 is the bottom line, 1 means yang, and bits 6 and 7 are zero. Moving fires for one sample on publication when the resulting pair differs.

- Oracle draws six independent lines. Values 6/7/8/9 have weights 1/5/7/3 for yarrow or 2/6/6/2 for coins, each out of 16.
- Mutation carries the target forward and draws conditional flips. With yarrow weights, yin flips with probability 1/8 and yang with 3/8. Coins flip either with probability 1/4.
- Passage moves the lowest remaining differing bit on each edge. The completed pair holds until the next edge starts a new cast.

These are probability models and two original sequencing rules. For reproducibility, advance a 32-bit unsigned state by multiplying by 1664525 and adding 1013904223 modulo 2^32. Take the high nibble r per line. A fresh line is yang for 4 ≤ r < 12. Flip for 3 ≤ r < 7 (coins 2 ≤ r < 6). For mutation compare r to 16 times the conditional probability.

## Kamea

Orders 3–9 use each integer 1…N² once as a harmonic. These are mathematical arrangements, with the Jupiter orientation shown below. Other orders need not match specific historical engravings.

    4 14 15  1
    9  7  6 12
    5 11 10  8
   16  2  3 13

A–D scan four successive rows or columns with cyclic linear interpolation. At order 3 the fourth repeats the first. The remaining two banks follow the main and opposite diagonals. For disjoint equal-amplitude partials within a complete bank the arithmetic mean harmonic index is (N²+1)/2. At Jupiter this is 8.5. This statement applies to the amplitude spectrum before Nyquist rolloff. It does not promise equal perceived brightness or constant power.

- Present defaults to 1, Future defaults to Present. Each bit selects 100% or 6% bank gain with a short slew. Mix is the bank sum divided by three. Headroom depends on the active banks.
- Morph fades from Present to Future. A patched Delta overrides it, 5 V for Present down to 0 V for Future. Scan CV adds one cycle per 10 V and clamps at the endpoints.
- V/oct is relative to C4. Shift adds 0–1 times the fundamental to every partial. Zero restores harmonic tuning. Partials taper above 45% of the sample rate and drop out at Nyquist. Level defaults to 10 V for unity.
- For an external change accent, run Moving through an attack/decay envelope into Level. For a slower sweep, replace Delta with a ramp.

## Patch Studio

Select **Namagiri → Yarrow → Kamea**, start the transport and monitor Master Aux. All three nodes use Composition mode in this preset. The palette entries also work separately. Save the patch with the project. Mix and all six individual audio banks are available. Use tracker CV for Scan and Level.

## Render the performance

Run from the repository root with FFmpeg on PATH.

```sh
cargo run --release -p leviathan-dsp --example moving_lines | ffmpeg -f f32le -ar 48000 -ac 2 -i - -af volume=-2dB -c:a pcm_s24le Moving-Lines.wav
```

The example drives the same engines directly at 128 BPM. It starts with dry Jupiter, adds bank panning and crossed delays at 7.5 seconds, then adds a second Kamea for bass and a synthesized kick at 15 seconds. At 30 seconds the cast switches to Mutation and a shifted order-six voice. Passage enters at 45 seconds. The last four bars return to Jupiter before the echoes die out. The starter preset isolates the three-node signal path without the performance automation or effects.
