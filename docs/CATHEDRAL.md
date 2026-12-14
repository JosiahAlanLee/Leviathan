# Cathedral • FX cartridge 01

Open [Vespers](../examples/cathedral.leviathan.json) and press Play. FM percussion feeds the hall, lane gates strike its strings, four tracker control lanes change the chord every eight rows, and ByteBus switches through Nave, Ascension, Belfry and Procession. The wet send passes through a reversing Waveset before returning to the hall. Disconnect Program to audition other selections by hand.

For your own song, add **Cathedral · FX Cartridge** under **+ Gain / FX**. The two Cathedral starter patches replace the current graph and insert the effect on lane 1. The second also patches in Waveset.

## Playing the cartridge

The three performance controls are Decay, Diffusion and Shimmer. Their audio-rate CV inputs add volts divided by ten. The selected program changes the routing and ranges of the underlying processing. The shared delay lines keep ringing through program changes. Routing weights move with a 12 ms time constant.

| Word | Program | What to listen for |
| --- | --- | --- |
| 0 | Nave | The modulated eight-line hall |
| 1 | Cloister | Shorter decay and a distinct early reflection |
| 2 | Silver plate | Brighter damping and stronger delay motion |
| 3 | Ascension | More shifted feedback and longer nominal decay |
| 4 | Crypt | Darker damping with both pitch intervals directed down |
| 5 | Belfry | More excitation and stronger return from the four strings |
| 6 | Psaltery | String sound in front of a quieter late field |
| 7 | Procession | Tempo-spaced repeating predelay feeding the hall |

A connected Program input selects a zero-based program with bits 0–2, including word zero. Program out carries this selection and the incoming clock. The inspector shows the live selection separately from the saved base program. The program automation control rounds to the nearest whole number.

- **Tuning.** Send a rising gate to Strike or use the tracker Trigger action to excite the resonators with a short deterministic noise burst. Try Psaltery with no stereo input. Change the root or the four semitone offsets as the strings ring. Changing string length bends the sound. Root accepts V/oct over ±4 octaves. The strings use fractional delays with a half-sample filter correction and have a practical delay range of 2–4,095 samples.
- **Shimmer.** Set two independent semitone intervals. Each pitch shifter uses overlapping delay reads. Both shifted signals feed the late network and contribute to the wet output. Extreme upward shifts can alias.
- **Tempo.** Use milliseconds or enable Sync for quarter-note beats at the current transport tempo. Procession always uses beats. Predelay tops out at 65,535 samples, about 1.37 seconds at 48 kHz. Changing tempo or time glides the read position.
- **Freeze.** The switch or a gate ≥1 V ramps into hold over 8 ms. The late network uses integer delays and unity feedback with an orthogonal mixing matrix. New excitation, pitch-shifted injection and the external return fade out. Dry audio continues. Release Freeze to resume decay.
- **Stereo.** The dry path keeps the two channels independent. The wet field intentionally distributes energy across both sides. Each string reaches both pickups with a 56/44 split, alternating the leading side. Individual resonances can still favor one channel. The send is wet only, even at zero Wet. Bypass passes the original stereo signal to the main output and silences the send. Bypass transitions, reset and sample-rate changes clear the tail. Saved projects store parameters, excluding live delay contents.

## External feedback

Route **FX send → processor → FX return**. Start with return gain at zero and bring it up gradually. Try Tau, Waveset or a filter. A return cable that closes a cycle reads the preceding sample. Acyclic return inputs keep normal routing. This exception does not authorize direct cycles into the main input. Internal gain is reduced with return gain to leave headroom. Wet and return audio are bounded to ±2 before the host output gain. A hot external processor can still saturate the loop. These bounds are not a master limiter.

## Implementation and verification

The generic Rust cartridge host handles eight program weights, three CV macros, freeze, trigger edges, dry/wet routing and an independent wet send. Cathedral is the first compiled cartridge. Programs share one engine. No external cartridge files, plug-in loading or hardware firmware are involved.

One slot is reserved per patch, including bypassed nodes. The host uses 934,064 bytes on the measured 64-bit Linux build. Initialization writes buffers in place. Reset invalidates their history using the write clock. Tests cover all programs, fractional tempo timing, freeze, live retuning, bounded feedback, tail decay, graph order, bypass, capacity and project persistence.

In two optimized standalone runs with Waveset in the loop, changing program and controls every 128 frames, no heap operations were observed during processing. Each run processed 4,096 blocks per sample rate. At 48 kHz the 99th percentile was 0.241–0.246 ms with no missed 2.67 ms deadlines. One run missed one deadline at 44.1 kHz. There were no misses at 96 kHz in these runs, though a previous revision missed four. This shared-host measurement excludes device and full-application overhead.
