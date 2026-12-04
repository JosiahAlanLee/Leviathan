# K2000 multichannel allocation gate

This follows the reconciliation of #110–#114 into main via #115.
The public standalone API is `k2000::multichannel::MultiChannelPool<24>`.
It does not replace the existing LayerPool, MonoProgram, tracker, rack or FFI.

## Contract

- Channels are zero-based MIDI channels 0–15. One active mono sample layer
  consumes one unit of the shared 24-layer sounding budget, whether its
  program is polyphonic, monophonic, or a 32-zone drum program.
- Note events supply a program. Poly slots capture their own program
  and channel; a different global definition is rejected while old
  externally modulated tails remain. Mono program or mode changes
  require the channel to be idle (or explicitly panicked).
- Select a program before rendering silence to start channel-global
  modulation. Identical definitions keep phase. Global modulation is
  advanced once per channel per frame, not per active layer.
- Each channel has independent controllers, sustain/sostenuto edges,
  held-note state and mono last-held-key priority. Poly held keys use
  two 64-bit words, with constant-time population counts in the audio path.
- Mono retarget/fallback runs the existing MonoProgram lifecycle, then
  admits its target layers before any frame renders. Both mono and poly
  can evict layers from other channels. Prefer released, then pedal-held,
  then physically held layers; bounded amplitude/low-note bonuses and
  oldest-event tie-break are software policy, not hardware measurement.
- New event layers are protected during that event. Excess layers are
  dropped in program order; stats report admitted layers, evictions and
  capacity drops. Mono stats include eligible continuing layers. A stolen
  mono layer remains silent until a later key event retargets it.
- Note-off is channel-local, including velocity-zero note-on, and may
  return allocation statistics when mono fallback activates other zones.
- Panic is per channel or all channels; preserves selected programs and
  the independently advancing shared global definitions.
- No implicit mix normalization, added pan or clipping. Host gain staging
  is required.

## Scope and tests

Fixed inline storage, no heap allocation or audio-thread locking. This is
a shared **sounding** budget, not a compact physical allocator: the existing
poly slot uses a full K2000Voice with one populated layer and each channel
reserves an optional three-layer MonoProgram runtime. These are deliberate
storage overheads. Mono retarget temporarily prepares candidates during the
event, not during render. A later layer-runtime refactor can compact storage.
Stereo keymaps are rejected, not duplicated or downmixed. Reverse-trigger
zones, multisample root transitions and exact hardware steal policy remain
unimplemented. No K2600 code or rack integration.

Regression coverage: mixed 24-layer saturation, cross-channel steals,
mono fallback at a small budget, channel-local note/controller/global
state, invalid/busy rejection, 32-zone drum overflow, zero capacity.
Run workspace tests, no_std and Android CI before merging. No local Rust
toolchain was available; these tests have not been run locally.

## K2600 intake (2026-12-04)

The submitted K2600 source and archive are substantial independent
proposals, not a drop-in replacement for the reviewed K2000 kernel.
The archive targets the older d6e11f8 baseline (post #103), and even its
incremental variant modifies K2000 source and rack integration. Do not
apply that patch wholesale.

Concrete follow-on blockers identified in the supplied source:

1. K2600Workstation counts note slots, not shared layer costs. Reuse
   the validated common allocation contract, accounting for stereo and
   KB3 reservations, before claiming the 48-voice budget.
2. Triple algorithm decoding uses modulo arithmetic rather than an
   individually verified topology table. Cascade input currently takes
   only the upstream left channel, multiplies it by 1.95 and clips it.
   Verify internal wire routing rather than treating panned audio as
   a serial wire. Require impulse/routing tests, not merely finite energy.
3. The K2600 source assumes `step_k2600_triple_buses`,
   `is_valid_k2600`, `with_kdfx_pair` and extended control-source
   variants that the reviewed K2000 kernel does not expose. Introduce
   these behind explicit versioned capabilities; avoid changing K2000
   routing or existing program encodings.
4. KB3 sustain currently skips note-off while sustain is down, without
   separate physical/pedal-held note masks. Release edges and velocity-zero
   semantics need tests. Ribbon CC arithmetic multiplies an i8 by two
   after casting; CC=0 overflows in debug builds. Correct in widened units.
5. KDFX auxiliary PAU cost is not checked against the documented 3-PAU
   budget in the proposal; insert runtime state is assigned by a moving
   cursor, so changing active blocks can transfer history across buses.
   Delay ranges and timing need sample-rate tests; the compact insert
   must be labeled an approximation, not the full engine. The full mix
   has implicit tanh and the workstation a 0.55 per-voice multiplier;
   keep any gain changes explicit.

The supplied 48 kHz stereo, 36-second demo is unclipped (peak absolute
L/R 0.8912 / 0.8476, RMS 0.1801 / 0.1777, correlation 0.6377).
It is a useful audition artifact, not a physical K2600 comparison or
proof that all algorithms follow the hardware topology.

Next gate: true stereo source/keymap accounting and channel separation.
Then multisample root and release-triggered zones. K2600-specific
implementation can be split into Triple wire graph, controller/KB3 and
KDFX modules rather than merging the entire rack patch.
