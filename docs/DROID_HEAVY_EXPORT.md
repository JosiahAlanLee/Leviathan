# Droid Stage 1 in Heavy exports

Heavy exports support the four classic Droid lane voices. Each playing Droid
lane uses one machine and has release spillover turned off. Assign the voice
in Lane Patch, or select the same Droid machine on each played step with
machine locks. SoundLocks can change the eight voice parameters from one
note to the next. Enable Note Gates to retrigger across adjacent full-gate
steps.

| Voice | Pd signal graph |
| --- | --- |
| Folded Phase (DFLD, 24) | Warps the read phase around the X-controlled knee, takes its sine, then applies the Y-controlled outer sine fold. |
| FM (DFM2, 25) | Advances a capped modulator in sample state. Y controls its ratio and X scales the modulator sine added to the carrier's phase. |
| Inharmonic (DINH, 26) | Advances independent second and third partials with X/Y ratios and separate increment caps. Adds their sines to the fundamental at weights 0.57, 0.28 and 0.15. |
| Phase Feedback (DPFB, 27) | Adds the previous raw oscillator sample, scaled by X, to the phase before the sine. Y controls the ratio and depth of a separate capped modulator. |

Each note message carries a capped fundamental increment, velocity, gate
length in samples, X/Y targets, the attack and release coefficients, the
phase offset, amplitude multiplier and level. The exporter calculates the
coefficients in the same order and precision as the native voice. Pd
subpatches use one-sample delays for the phase, 12 ms control slew,
exponential attack and release, and 3 ms retrigger crossfade. A note edge
resets the phases and envelope while retaining X/Y history. In a retrigger,
the crossfade starts at the previous output sample.

The Pd graph carries a sine expression for preview. When Leviathan compiles
the bundle, it binds that sine primitive in the generated C++ to the native
double-precision range reduction and polynomial, with one rounding to
float. Phase Feedback in particular can diverge after a single rounding
difference. Use the C/C++ files produced by Leviathan's **Compile C/C++
sources** option for the verified implementation.

## PCM comparison

The voice comparison uses static authored parameters, **48 kHz**, scalar
Heavy processing, and ESP off. The tests render the exported Pd lane
abstraction through hvcc and g++ and compare it to the native rack's dry
lane output with the fixed test gain removed. The two straight 120 BPM
cases each cover 72,000 samples. It plays a held note, retriggers on
the next row while the old note is sounding, and samples the release and
return to silence. Both sequences change all eight parameters across notes,
including X/Y targets that slew during the notes. They reach MIDI 127 to
exercise the increment caps, and the reverse sequence reaches MIDI 0.

The limits are max absolute error ≤ `2e-4` and relative RMS error ≤ `1e-4`.

| Voice | Sequence | Max absolute error | Relative RMS error |
| --- | --- | ---: | ---: |
| DFLD | Low to high | 1.19209290e-7 | 9.48415218e-8 |
| DFLD | High to low | 1.19209290e-7 | 1.01673699e-7 |
| DFM2 | Low to high | 1.19209290e-7 | 9.32821987e-8 |
| DFM2 | High to low | 1.19209290e-7 | 9.18566997e-8 |
| DINH | Low to high | 5.96046448e-8 | 9.75305406e-8 |
| DINH | High to low | 5.96046448e-8 | 9.46267152e-8 |
| DPFB | Low to high | 1.19209290e-7 | 9.19897727e-8 |
| DPFB | High to low | 1.19209290e-7 | 9.16868574e-8 |

### Off-grid and fractional-tempo timing

The 120 BPM off-grid case uses swing, two nudged steps and a three-hit
ratchet. Its first ratchet hit steals a sounding note at sample 7,416.
At 133 BPM, the straight and swung cases each compare one pass. The
straight case schedules a one-sample offset that exercises delays below the
legacy 0.05 ms cutoff.

| Voice | Case | Max absolute error | Relative RMS error |
| --- | --- | ---: | ---: |
| DFLD | 120 BPM off-grid | 5.96046448e-8 | 9.23547222e-8 |
| DFLD | 133 BPM straight | 1.19209290e-7 | 9.30954678e-8 |
| DFLD | 133 BPM swung | 5.96046448e-8 | 9.41579717e-8 |
| DFM2 | 120 BPM off-grid | 5.96046448e-8 | 9.44602857e-8 |
| DFM2 | 133 BPM straight | 1.19209290e-7 | 9.33954723e-8 |
| DFM2 | 133 BPM swung | 5.96046448e-8 | 9.67511780e-8 |
| DINH | 120 BPM off-grid | 5.96046448e-8 | 9.77809176e-8 |
| DINH | 133 BPM straight | 5.96046448e-8 | 9.79168802e-8 |
| DINH | 133 BPM swung | 5.96046448e-8 | 9.84669967e-8 |
| DPFB | 120 BPM off-grid | 5.96046448e-8 | 9.15461007e-8 |
| DPFB | 133 BPM straight | 1.19209290e-7 | 9.09098424e-8 |
| DPFB | 133 BPM swung | 5.96046448e-8 | 9.35526058e-8 |

At 133 BPM the score clock truncates each 5,413.534-sample tick to 5,413
samples. The 12-tick loop takes 64,956 samples in Heavy, about 6.41 samples
(0.133 ms) shorter than its native musical duration. The wrapped clock
started 7, 13 and 20 samples early on the first three repeats in both the
straight and swung probes. The manifest flags this repeated-loop limitation.

### Stock hvcc sine measurement

A separate scalar C++ build of the two straight 120 BPM cases used hvcc's
stock sine. The values below measure the difference against the same native
reference. Phase Feedback reached 2.15 peak absolute error as its one-sample
recurrence amplified rounding differences. The exporter uses the native
sine binding for all four voices.

| Voice | Case | Max absolute error | Relative RMS error |
| --- | --- | ---: | ---: |
| DFLD | Low to high | 2.68220901e-7 | 1.00689485e-7 |
| DFLD | High to low | 1.78813934e-7 | 1.01989721e-7 |
| DFM2 | Low to high | 2.98023224e-7 | 1.10517243e-7 |
| DFM2 | High to low | 2.98023224e-7 | 9.22748130e-8 |
| DINH | Low to high | 5.96046448e-8 | 9.73840645e-8 |
| DINH | High to low | 1.19209290e-7 | 9.39748136e-8 |
| DPFB | Low to high | 1.13770592e0 | 1.02315783e0 |
| DPFB | High to low | 2.15288115e0 | 9.49965558e-1 |

The whole score mix, live morphs, score-control programs, probability and FILL
changes, other sample rates, SIMD, ESP, and desktop Pd playback are outside
these comparisons. The manifest records the lane scope and the compiled host
contract. See [Heavy processing parity](HEAVY_PARITY.md) for the mixer and
effects scope.

## Native-only voices

Droid Resonator Lattice, Coupled Phase, Neural Spectrum, Recurrent Spectrum,
Granular Memory, Spectral Imprint, and ESQ-1 Hybrid require native playback or
native WAV/stem export. Patch Studio graphs remain native-only.
