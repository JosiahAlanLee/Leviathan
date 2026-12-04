# Jungle sampler integration

The standalone Jungle components are now available from the VarSampler lane
without changing its machine ID, default sound, or existing project macros.
Open the Voice deck for VarSampler (including a step machine override) and
select **Sampler grain & converter…**. The editor is staged: Apply commits
the lane settings; Revert restores the applied values. The starting presets
are optional combinations, not fixed instruments.

- Source: Classic, Cyclic, Quadrature (sample-backed).
- Grain: source speed, note-pitch multiplier, grain duration, cyclic overlap,
  explicit one-shot or release time. Zero speed freezes the selected region.
- Converter: Bypass, Linear16, S950-style clocked 12-bit; independent clock
  frequency, downward tracking and optional carry error.
- Filter: Bypass or six-pole Butterworth; cutoff and downward tracking are
  independent of converter selection.

Classic retains the original sampler, envelope, filter and gain. Optional
converter/filter processing then colors that output. Grain playback bypasses
the legacy filter and gain and owns its release. Existing bank selection,
sample region and trim/slice controls are reused. Legacy timbre macros are
not reinterpreted as stretch parameters and are disabled in the grain editor
context. Bank and window latch on attack; note pitch remains live. The
existing lane mixer and pan remain in control. The source is mono, as before.

The adapter uses the classic or extended bank memory without copying samples.
It shares the existing mutually exclusive chip runtime storage with CZ and
OPM, preserving their patches and the existing rack size assertion. Lane
settings survive voice reset and machine changes; release spillover clones
the active runtime into the existing separately allocated tail storage.
Changing settings restarts a held sampler note. Existing capture playback
and true routed-audio paths are unchanged. When the requested route falls
back to bank playback, the selected bank mode applies.

The project `instruments.jungle` block is versioned and validated; omitted
settings default to classic with both output processors bypassed. Native
live playback and WAV/stem export apply the same settings. Heavy/hvcc does
not implement these algorithms; export rejects a configured VarSampler
lane or active step override rather than silently substituting classic
playback. Disable the settings explicitly for a Heavy target.

The live H3000-inspired delay splicer remains an independent DSP API from
PR #92. It is not a rack effect in this PR: it needs caller-owned delay
storage and routing/persistence for arbitrary audio. Likewise, arbitrary
source converter/filter insertion is a later routing feature. This PR
exposes independent source/converter/filter choices on bank sampler lanes,
not a general-purpose graph.

Verification: the #92 standalone tests passed before merge; this integration
adds bank/window latching, independent converter selection, held note
release, CZ/OPM/Jungle patch retention and a Jungle machine override in the
multi-rate live/WAV parity fixture. The old default PCM golden is retained.
Require the full workspace, no_std memory assertion and Android checks before
merging. Hardware parity and listening tests remain outstanding.
