# YM2414 / OPZ review

This is a standalone core and compact mono voice, not a replacement for the
existing YM2151 FM4 backend. All eight submitted archive variants contained
the same 3,115-line source; none of their obsolete rack integration diffs
are applied. Eight original authored patches are retained. No factory
patch ROM, instrument firmware, MIDI SysEx importer or TX81Z performance
mode is included.

## Fixed-frequency correction and reference boundary

The [TX81Z owner's manual, printed p. 17](https://manualzz.com/doc/1897367/yamaha-tx81z-owner-s-manual)
describes fixed-frequency ranges from 8–255 Hz through 1024–32640 Hz.
The pinned ymfm OPZ implementation uses 75 fractional phase units per
nominal Hz, a 12-bit substep and a 20-bit oscillator phase accumulator.
At 3.579545 MHz / 64 this gives about 1/1024 of the intended frequency.
The default NominalHz mode multiplies the coefficient by 1024 (76800);
the original PinnedYmfm scale is explicitly selectable on the full core
for upstream comparisons. The raw frequency/range encoding is otherwise
unchanged. The submitted FixedKnockSub patch had coarse=12, range=3
(nominal 1536 Hz, original effective ~1.5 Hz), despite its 192 Hz comment.
Range=0 now targets ~192.022 Hz. This is an arithmetic correction to the
documented units, not evidence of measured chip fidelity. High fixed
frequencies can alias; no additional post-synthesis filtering is imposed.

## Other corrections

- Normalize key-code offsets in signed 64-bit arithmetic and clamp to the
  valid phase table domain, including large positive/negative dual-LFO PM.
- The compact voice now uses the full shared random-LFO table algorithm
  (not two independent last-index approximations) and explicit virtual
  channel-7 noise. Its state budget is 1024 bytes instead of 480 bytes;
  no existing rack size limit changes. The full core retains its 2560-byte
  assertion. Rack integration must measure its own memory usage.
- Explicit patches own the register values; old SoundLock macro overrides
  apply only in the deliberately non-custom preset mode. Modulator TL is
  not altered by an unlocked macro. Carrier velocity attenuation remains
  a tracker adaptation, not TX81Z key-velocity-sensitivity emulation.
- Valid positive triggers only; sync the new patch before applying LFO
  reset. A held gate alone does not resurrect a silent/invalid trigger.
- Zero-history reconstruction does not clock the chip ahead of host time.
  Normalization is signed PCM / 32768. No legacy calibration multiplier,
  arbitrary clipping or extra stereo processing. The compact voice is mono;
  the full core retains native OPZ output routing (mono/both or right,
  not independent OPM-style left/right pan).
- Process elapsed timer clocks chronologically without narrowing arbitrary
  u32 clock counts to i32.

## Verification

Rust tests check the fixed substep arithmetic, extreme phase offsets,
explicit patch isolation, invalid triggers, no resampler preadvance,
compact/full native channel-7 comparison with two random LFOs and fixed
operator, all eight waveforms, and the eight original patches' audible
output and release drainage. The fixed arithmetic check distinguishes
corrected and reference modes. The old source's 545,200-sample parity claim
is not independently verified.

Run `cargo check -p leviathan-dsp --no-default-features` and
`cargo test -p leviathan-dsp`, then run the independent reference harness:

```sh
python3 tools/check_ym2414_parity.py --ymfm /path/to/clean/pinned/ymfm
```

The reference runner selects PinnedYmfm mode, not the corrected nominal-Hz
mode. It exercises algorithms, native output routing, all operator
waveforms, shadow writes, dual LFO, key-off/retrigger, noise, multichannel
and fixed-reference cases. The comparison is exact native stereo PCM.
It requires Cargo and a C++17 compiler and a clean checkout at the pinned
commit; it does not fetch or execute downloaded code. Timed bus/IRQ and
physical hardware comparisons require further fixtures. Neither this
harness nor the Rust tests have been executed in the review environment.

## Follow-on

Once the standalone gate passes, expose OPZ as a third explicit FM4
backend, alongside the current OPM default and legacy FM4. Use shared
runtime storage, separate persisted OPZ patches, register editor with all
eight waveforms/fine/fixed/EG shift/pseudo-reverb and explicit routing.
Do not silently replace existing OPM patches or reuse their macro locks.
Keep the existing mixer pan and native export path. Heavy/hvcc must reject
unsupported OPZ settings rather than synthesize an unrelated sound.
