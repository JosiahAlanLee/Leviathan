# H3000-inspired live lane pitch splice

An independent stereo insert using the live dual-delay processor introduced
in #92. It does not require Jungle grain playback, a sample bank, or a
particular synth. Open the Mixer deck, select the tracker lane and press
**Live pitch splice…**. The staged editor has explicit enable, pitch ratio
(0.125–8), optional note-CV tracking relative to C4, cycle period (2.5–60 ms),
and linear wet mix. Apply commits the lane settings; Revert restores the
applied values. Ratio shortcuts are exact ratios (0.5, 1, 1.5, 2).
The default is disabled on every lane.

## Signal boundary

    instrument / capture / supported routed source
      + existing release tails
      -> lane sweep (if selected)
      -> optional live pitch splice
      -> existing lane mute / level / pan
      -> capture tap, downstream routing, dry stem, delay and FX sends
      -> existing master

The insert acts on actual stereo audio, not stored PCM, without altering
note timing, sampler pitch, machine identity, stereo pan or other lanes.
It is not a master-bus effect or a new external audio-device input. An
existing captured stereo stream and supported internal routed source are
valid inputs. The lane's effect continues through rests and mute; note
tracking holds the last gated CV through release. Before the first note,
the tracking ratio is unity. The fixed ratio and note ratio multiply and
are bounded to the splicer range.

The wet path uses complementary Hann windows and two independently
re-anchored delays. Pitch updates are latched at each head's zero-weight
boundary. Unity wet has one frame of latency; other settings have
time-varying delay. Dry is not latency-compensated, so intermediate mixes
can produce comb filtering. No added feedback, detune, saturation, mono
collapse, gain normalization or stereo widening.

Enable/disable, cycle changes, source-routing changes, and rack voice reset
invalidate the affected delay history. Ratio, tracking and mix changes
retain it. A zero wet mix passes dry exactly while keeping the enabled
processor's history current. Cycle changes are not seamless automation;
an explicit Apply may interrupt the wet tail. Bypass is exact and does
not run the processor.

## Host storage and portability

`splice_insert::LaneSplice` is the no_std configuration.
`SpliceBank` owns small per-lane processing states; the caller supplies
one contiguous stereo history buffer split into independent lane rings.
The app's `SpliceHost` allocates the maximum required size at audio worker
creation, outside the callback, so changing cycle or ratio needs no
allocation. At 48 kHz, 60 ms and the maximum ratio, the six histories
require approximately 0.97 MB total (about 3.87 MB at 192 kHz). No sample
history resides inside SynthRack, and its existing compile-time 256 KiB
limit remains unchanged. Offline rendering allocates history only when
an insert is enabled. The bare DSP API accepts optional storage; callers
with missing/insufficient storage receive dry signal, while the application
supplies the required capacity. Replacing the buffer requires resetting
the bank state.

The versioned project `instruments.splice` block is additive and validated.
Projects without it remain bypassed. Live playback, offline preview and
native WAV/stem export share the DSP path. Heavy/hvcc does not implement
this processor and rejects enabled inserts rather than silently changing
the sound. There is no attempt to emulate an H3000 ROM or analog stage.

## Verification gates

- Existing standalone spectral, unity and stereo tests from #92.
- Per-lane isolation, epoch invalidation, exact bypass, zero-mix history,
  missing-storage safety and actual rack capture-tap unity latency.
- Project roundtrip, fixed and note-tracked inserts in existing sample-for-
  sample live/export tests at supported rates, Heavy rejection.
- Full workspace, no_std size limit and Android preview CI. This integration
  was not compiled locally; no hardware fidelity or listening claim.
