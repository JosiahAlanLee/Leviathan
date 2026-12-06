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
lane output with the fixed test gain removed. Each case covers 72,000
samples of a straight 120 BPM pattern. It plays a held note, retriggers on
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

The whole score mix, live morphs, score-control programs, probability and FILL
changes, repeated loops, fractional-tempo drift, other sample rates, SIMD,
ESP, and desktop Pd playback are outside this comparison. The manifest
records the lane scope and the compiled host contract. See
[Heavy processing parity](HEAVY_PARITY.md) for the mixer and effects scope.

## Native-only voices

Droid Resonator Lattice, Coupled Phase, Neural Spectrum, Recurrent Spectrum,
Granular Memory, Spectral Imprint, and ESQ-1 Hybrid require native playback or
native WAV/stem export. Patch Studio graphs remain native-only.
