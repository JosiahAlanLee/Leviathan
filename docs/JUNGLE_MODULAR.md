# Modular Jungle DSP

This first integration takes the cyclic-grain, sampler conversion, filter and
quadrature splice concepts from the submitted `Jungle.rs` (BSD-3-Clause,
Copyright 2026 Josiah Lee and Leviathan contributors). These are original
time-domain approximations, not verified reproductions of Akai or Eventide
firmware. The submitted combined VarSampler replacement is deliberately not
applied. No existing machine ID, SoundLock mapping, stereo mixer, export
path or rack state size changes.

| Module | Input | Output |
| --- | --- | --- |
| `jungle_stretch::GrainPlayer` | borrowed PCM region, source/host rate, gate and parameters | uncolored mono grain stream |
| `jungle_converter::SamplerConverter` | arbitrary stereo audio, pitch ratio | optional held 12-bit or 16-bit stereo stream |
| `jungle_filter::TrackingFilter` | arbitrary stereo audio, pitch ratio | optional six-pole Butterworth response |
| `jungle_splice::LiveSplice` | arbitrary live stereo frames and caller-owned ring | quadrature pitch-spliced stereo stream |

The same processing components can be used separately, or explicitly
connected in a host-owned graph. S1000-style cyclic repetition and
S950-inspired output coloration are not inseparable modes. S950 clock and
cutoff tracking can be chosen independently, and no S950 clock or filter is
implicitly enabled by the grain algorithm. Converter and filter default to
exact bypass. The live splicer is an explicit wet processor.

## Starting configurations

The following are starting points, not model-specific measured presets:

- S1000 cyclic: cyclic grain player, 10.5 ms cycles, 22% overlap,
  anchor rate 0.30 and pitch ratio 1, linear 16-bit output, filter bypass.
- S950-colored cyclic: same source, nominal 26 kHz sample-and-hold,
  signed 12-bit words, optional centered carry error, downward clock and
  cutoff tracking, nominal 9 kHz cutoff.
- Grit: disable clock or cutoff tracking independently; no compulsory
  alias-reduction prefilter is installed.
- H3000-inspired live splice: 18 ms dual delay windows with complementary
  Hann weights, ratio driven by a pitch control, no converter or filter
  unless separately selected. The sample-backed Quadrature algorithm
  is also available, but is not a live-input processor.

## Usage

```rust
use leviathan_dsp::{
    jungle_stretch::{GrainPlayer, StretchParams, GateRelease},
    jungle_converter::{SamplerConverter, ConverterModel, ClockTracking},
    jungle_filter::{TrackingFilter, FilterModel},
    jungle_splice::{LiveSplice, SpliceParams},
};

let pcm = [8192i16; 4800];
let mut grain = GrainPlayer::new();
let params = StretchParams { anchor_rate: 0.25, ..Default::default() };
let x = grain.step(&pcm, 48000.0, 48000.0, Some(1.0),
    true, false, GateRelease::Seconds(0.02), params);
let mut converter = SamplerConverter::new(ConverterModel::S950 {
    clock_hz: 26000.0, tracking: ClockTracking::Downward, carry_error: true,
});
let mut filter = TrackingFilter::new(FilterModel::Butterworth6 {
    cutoff_hz: 9000.0, tracking: ClockTracking::Downward,
});
let y = converter.process([x, x], 48000.0, params.pitch_ratio);
let output = filter.process(y, 48000.0, params.pitch_ratio);

// Independent live effect: allocate history before entering audio callback.
let p = SpliceParams { pitch_ratio: 1.5, cycle_ms: 18.0 };
let mut history = vec![[0.0; 2]; LiveSplice::required_frames(48000.0, p.cycle_ms)];
let mut splice = LiveSplice::new();
let wet = splice.process(output, 48000.0, p, &mut history).unwrap();
```

The 18 ms, 48 kHz live ring requires 6,052 stereo frames (48,416 bytes)
to cover all supported ratios 0.125–8. At unity the wet path has a one-frame
delay; at other ratios there are time-varying delays. The ring is not
embedded in SynthRack, and allocation belongs to the host. Insufficient
capacity returns an error; the caller decides whether to bypass or reject
the configuration. Changing the cycle length, host rate or ring length
resets history; changing pitch latches separately at each head's zero-weight
boundary. The API intentionally does not promise seamless cycle-length
automation. Keep one ring per live processor and reset when replacing it.

## Corrections to the prototype

- Source distance is accumulated in source frames and advanced in whole
  grains at the cycle boundary; the fractional remainder survives changes
  in pitch and stretch. Source traversal time is independent of pitch.
- Loop selection and release duration are latched; gate-off does not
  silently change read topology. Zero stretch can freeze indefinitely
  until an explicit release. The start fade depends on elapsed time,
  not anchor movement. Invalid/zero velocity cannot produce a note.
- Signed 12-bit digital zero is exact; carry-error approximation is
  optional. Stereo channels share the latch clock without crossfeed.
- Butterworth state is separate from the converter; cutoff tracking is
  an independent option. Nonfinite controls are sanitized.
- Live pitch shifting operates on actual incoming audio, not stored PCM.
  History reads respect the number of frames written since reset.

## Verification and later integration

Unit tests cover exact 4x transport, discrete cyclic advancement, modulation
distance conservation, loop-preserving release, unity playback, 100 Hz
frozen-grain periodicity, zero conversion, latch clock, six-pole filter
response, stereo isolation and a live 200-to-300 Hz shift.
The grain state retains a compile-time 128-byte budget; the processor ring
is external. The DSP is allocation-free and no_std-compatible by design.

Run the existing workspace CI and no-default-features check before merging.
Hardware comparisons and listening tests remain outstanding. The submitted
audio demo is an aesthetic target, not proof of bit-exact emulation. A later
PR should expose these as independent sampler algorithms and assignable
effects, with explicit persisted routing, preallocated history, identical
live/export configuration and migration tests. Old VarSampler macros should
not be reinterpreted behind the user's back.
