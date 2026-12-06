# Native processing in Heavy exports

Heavy exports now implement the native mixer EQ, Drive, and floating-point BEND/Echo processing. The exporter emits Pure Data graphs and compiles them with hvcc; it does not substitute a rendered recording or require the Rust engine in the game host.

The verified target is **static authored parameters, 48 kHz, scalar Heavy processing, and ESP off**. This is processing parity for matching input audio. The four classic Droid
lane voices also have a separate [PCM comparison and export scope](DROID_HEAVY_EXPORT.md).
The older Heavy voice models and gameplay mix still differ from native song playback.

## Implemented processing

| Stage | Exported behavior |
| --- | --- |
| Lane and master EQ | Native ordered sections, all six bands, both steep cuts, and bypass. Coefficients come directly from the native designer. |
| Lane and master Drive | Tape, Tube, Diode, Fold, Crush, bias, tone, trim, stereo automatic gain, and dry/wet mix. |
| Drive oversampling | Native 33-tap half-band stages at 2× and 4×, including 16- and 24-sample dry compensation. Crush retains its native unoversampled hold/quantization behavior. |
| BEND Space | Native quadrature frequency shifter, stereo diffusion, four-line Hadamard tank, damping, feedback, freeze, quiet restart, return clipping, and post-clipping Space level. |
| Echo | Fractional delay, tone/guard filtering, spread, frequency shift inside or outside feedback, feedback safety curve, and feedback Drive. |
| Combined return | The native Echo-to-Space blend and the independent direct Echo and Space output gains, including fully dry/muted routing endpoints. |

Lane EQ and Drive run before the final fader, pan, and both sends. Master EQ and Drive run after dry audio, the shared delay, and the BEND return are summed. Echo Drive processes the feedback path before the safety curve and delay write. The reference-loudness probe now includes configured EQ and Drive.

Disabled EQ and zero-mix Drive preserve the bypassed signal even when their dormant settings have been edited.

## Audible changes when regenerating an export

The previous Heavy Space effect was a separate Cistern approximation. The new graph uses native BEND's delay geometry, frequency shifting, damping, feedback, and `0.85` return gain before clipping. The saved `space_mix` and `space_level` now reach the return. Echo settings now produce the native floating-point echo path instead of changing the old tank's approximate geometry.

The former game-driven additions to tank shift (`nr_menace`) and tank damping (`nr_room`) are removed from this effect. Those receivers retain their existing voice/gameplay uses. BEND now follows its authored settings.

EQ and Drive settings that previously disappeared from exported audio now affect it. These can change level, tone, distortion, latency, and feedback behavior. There is no new native synthesis or routing change in this work: native APIs expose existing coefficients and processors, and shared helper extraction retains the native arithmetic.

### Mix profiles

`instruments.heavy_calibration` keeps its existing meaning and default of `false`:

- **`false` / game:** retains legacy voice levels, ducking, shared-delay coloration, sub crossover, final filtering, Padé limiter, and host loudness trim. These feed the new effect processors at the game profile's levels.
- **`true` / native calibration:** uses the existing calibrated voice paths, the native `0.45` lane level scale, native `0.5` FX-send scale, and the native 8 Hz DC coefficients and linked knee limiter. This improves matching but does not turn the separate legacy voice and shared-delay implementations into the native engine.

Use the same input level when comparing nonlinear processing. A matching Drive algorithm can sound different when the selected mix profile drives it harder.

## Generated host contract

`uzdoom_manifest.json` includes an additive `render_contract` object with the sample rate, SIMD define, floating-point flags, mix profile, effect implementation, and relevant exclusions.

Build generated C/C++ with:

```text
-DHV_SIMD_NONE=1 -ffp-contract=off -fno-fast-math
```

Use **48,000 Hz**. The tested host processes **64 frames per call**. Generated C rejects a non-scalar build and fast-math; both exported C factories return null for a sample rate other than 48 kHz. Hosts must check the factory result. The exporter verifies the expected hvcc factory layout when applying those checks; the supported compiler is **hvcc 0.17.3**.

Scalar scheduling matters because the generated state equations use one-sample feedback buffers. Processor subpatches contain `block~ 1` for Pd's scheduling; hvcc ignores that setting and uses its own scalar schedule. The numerical gate executes generated C, not a desktop Pd interpreter.

## Why the graph is explicit

All processing was derived from Leviathan's existing BSD-3-Clause native DSP. No GPL DSP implementation was copied or adapted. hvcc is an external build tool; its generated runtime retains its ISC notices.

EQ reuses `EqSettings::coefficients` and reproduces native transposed Direct Form II state. Heavy's built-in biquad has a different state form; its floating-point rounding was measurable in cascaded low-frequency bands. Drive reuses native coefficient, half-band, Crush, and Tube-bias helpers. Its 4× graph expands both half-band stages in their original summation order.

Finite-range identity operations prevent hvcc from replacing separately rounded products and sums with explicit fused operations. Tone, DC, power followers, Echo guard filters, and phase accumulators retain their native state update order. This matters in nonlinear feedback, where small differences can become audible local errors.

Drive's portable square root uses a seed just above the hardware root followed by the same four Newton updates. The seed method was checked against all 16,777,216 float32 values in `[1, 4)` and additional randomized exponent coverage. Tube's constant offset comes directly from the native helper.

Crush captures frame zero explicitly and periodically re-anchors its sample clock after an integer number of hold cycles. Zero gains emit literal zero signals, and blend endpoints select the remaining signal directly. These avoid two observed hvcc 0.17.3 behaviors: an ignored `samphold~` reset message, and elimination of a live sum when another branch produces zero through multiplication.

## Verification

Run the rendered comparisons with hvcc and a C++ compiler available:

```sh
LEVIATHAN_REQUIRE_HEAVY_TESTS=1 \
  cargo test -p leviathan-app --lib heavy::parity_tests:: -- --nocapture --test-threads=1
```

The tests generate the production Pd processor graphs, compile their C++, feed identical stereo float32 input into native and Heavy processors, and compare samples without time alignment. Input includes impulses around host-block boundaries, different tones per channel, deterministic noise, DC, silence, delayed excitation, and a long quiet gap.

Coverage includes every EQ band and steep cut, combined EQ, quarter-rate coefficients, all Drive modes at 1×/2×/4×, dry/wet and automatic gain, Crush timing, shifted/frozen/clipped Space, fractional/driven Echo, and the composed return's blend endpoints. Bypassed processors must be bit-exact. Other cases require maximum absolute error at most `2e-4` and relative RMS error at most `1e-4`. The thresholds are fixed; tests do not compensate for latency or select a favorable alignment. Failures retain the Pd, generated sources, and comparison PCM.

The dedicated **Heavy audio parity** workflow installs the pinned compiler, runs all Heavy tests (including complete-score compilation/rendering), and makes missing tools fatal. Normal developer tests may explicitly skip these external-tool checks when the tools are unavailable. The suite also tests incorrect sample-rate rejection and compile-time rejection of unsupported SIMD/fast-math options.

The existing complete-score compilation/render smoke test additionally exercises lane 8 EQ/Drive, master processing, driven Echo, and Space trim through production export wiring. The ordinary workspace and `no_std` gates remain required.

## Remaining parity work

These are separate gaps, not covered by the processor comparisons:

- **Voice models:** Heavy still has separate approximations and substitutions. FM Percussion currently maps to ElectroPerc; several other machines also use legacy models. The new native low cutoff behavior of SubBass/VarSampler is not reproduced by those older filter models.
- **Unsupported native systems:** Droid Stage 2 and 3 voices, ESQ-1 Hybrid, native OPM/OPZ FM, modeled percussion backends, Jungle extensions, live splice, enabled Patch Studio graphs, and named score-control programs retain their existing preflight exclusions. The new control LFO and ANS/Patch Studio controls therefore are not exported by this work.
- **ESP:** chip-rate conversion, fixed-point node/coefficient/memory behavior, and the optional 64K limit are not implemented in the new graph. The manifest identifies an enabled ESP configuration as outside the verified scope.
- **ByteBus Echo timing:** the exporter still uses nominal sixteenth-note timing. It does not reproduce native clock acquisition, measured swing/rate changes, or the 50 ms delay-time glide. The PCM comparisons exercise fixed delay times and Free-mode returns; Transport exports calculate a static delay from the authored BPM and ratio.
- **Other processing:** lane inserts and the legacy shared delay/voice/gameplay paths still need their own ports and rendered comparisons.
- **Performance:** these tests establish audio behavior, not CPU headroom on a game host or stage hardware. No physical audio/MIDI timing claim follows from them.

The next parity increments should reuse this rendered comparison gate and add a failing fixture for the particular native behavior being ported.
