# Waveset and Tau Transform

Play [Glass Relay](../examples/waveset-tau.leviathan.json). Chord Stab on lane 1 goes through Waveset and then Tau. FM Percussion on lane 2 feeds both B inputs. The mixer keeps the donor out of the direct mix. The tracker word selects different combinations every four rows. Turn Tau's Wet to zero to hear Waveset alone.

For an existing session add either module in Patch Studio, or choose its **lanes 1 + 2** starter preset. The presets replace the patch graph and return the result to lane 1 in Replace mode. In the presets the second lane retains its own mixer level. Disconnect B to use A for both inputs.

## Waveset

Start with a sustained note. Let a few cycles pass, engage Hold cycles, then raise History depth and try Reverse. Use A → B to sweep from A's shape to B's shape while keeping A's duration. Try setting Duration grid to 2 ms to pull the measured periods onto multiples of 2 ms. Pitch V/oct acts after quantization.

A waveset spans successive rising zero crossings. The detector arms below the negative threshold. Minimum ms groups very short excursions. Raise either control if noise breaks up the note. One dominant channel sets the cuts for both sides of each input. This preserves stereo timing with antiphase signals. A short blend at each join reduces discontinuities.

- Each group takes up to 16 recent cycles in newest-to-oldest order. Repeats plays each selected set 1–16 times. Live playback may skip incoming cycles. Hold freezes both histories for uninterrupted looping. Trigger starts a new group. Cycle sends a one-sample gate at each playback boundary.
- ByteBus bits 0–3 set the group's starting age. Bit 4 flips Reverse. Bit 5 forces B. Morph CV adds V/10 to A → B. Both sources are read using linear interpolation at the same fractional cycle position.
- Each input stores 8,192 stereo frames. Durations are bounded to 4–4,096 samples. The wet path needs two valid crossings. Unavailable history falls back to the latest completed cycle. During long repetitions, overwritten material reads as silence. Hold before slowing down a long group. Rapid transposition can alias.

## Tau Transform

This is an original two-source transformation using AGG32 analysis. Try a melodic voice on A with speech or percussion on B. Set all five blends to A. Move Attacks toward B for the articulation, then move Spectral envelope for the broad color. Pitch works best with a single strong note on each side.

| Control | What changes | ByteBus bit forcing B |
| --- | --- | --- |
| Partials | Crossfade two banks of up to 32 tracked sinusoidal components each | 0 |
| Residual noise | Blend measured energy outside tonal peaks, resynthesized with eight filtered noise bands | 1 |
| Attacks | Blend recorded stereo samples weighted by a fast/slow onset detector | 2 |
| Spectral envelope | Reweight partial amplitudes using a smoothed eight-band energy profile | 3 |
| Pitch | Retune partials using a fundamental estimate scored by harmonic support | 4 |

Morph CV adds V/10 to the five blends. Pitch V/oct transposes the partials. The second output reports the selected fundamental before transposition at 100 Hz/V, capped at 10 V. If only one pitch is available it supplies the estimate. Without a usable reference the corresponding partials keep their measured frequencies.

**Hold and loop capture** freezes the last 128 analysis hops (32,768 samples, about 683 ms at 48 kHz). Each layer then has its own playback rate from 0× to 2×. For example, set Partials to 0.5×, Attacks to 1.5× and Pitch to 1×. Zero parks a spectral layer and silences the attack reader. The attack reader resamples audio, so its pitch changes with speed. Trigger rewinds the held cursors. Live analysis always follows input time.

The analysis window is 2,048 samples with a hop of 256. Zero padding captures the opening attack. The first estimate arrives after 1,024 samples (21.3 ms at 48 kHz). Partial amplitudes and frequencies ramp between estimates. These layers overlap. They are not a lossless separation. Chords, dense crossings and weak fundamentals can yield octave jumps. The residual is a noise model. Reconstructed partials and noise use shared excitation across channels with separate side levels, so original phase and stereo width can change. Attacks retain their recorded channel samples.

## Session behavior

Both modules have immediate dry paths. Set Wet to zero to hear input A. Both support existing named controls, graph editing, bypass, reset and transport modes. A Hold gate at 1 V or above also engages Hold. Presets save settings and the Hold switch, excluding captured audio. Release Hold to record fresh material after loading, resetting, bypassing or changing sample rate.

One node of each type is allowed per patch, including bypassed nodes. The host preallocates both processors in place. On 64-bit Linux, Waveset uses 132,328 bytes and Tau uses 751,768 bytes. Neither needs heap allocation, file access or locks during processing. These modules use the native Rust patch runtime.
