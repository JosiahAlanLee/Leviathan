# K2000 V.A.S.T. standalone review

This imports the supplied K2000 kernel as an independent no_std module.
The two submitted integration patches target older rack layouts; neither is
applied. The existing VastFunSynth and VastK26Synth remain unchanged.
There are 31 numbered algorithm cases, 55 FUN selectors, 26 non-off LFO
shapes, seven-stage envelopes, sixteen original programs, and a standalone
24-note-slot software workstation. These are not claims of physical
instrument or full algorithm/function parity.

## Corrected behavior

- Separate SVF state per DSP slot: the previous F2/F3 alias shared the same
  filter integrators when a route contained two independent one-slot filters.
- Equal-power panning now uses sqrt((1-p)/2), sqrt((1+p)/2), with unity
  endpoints. The submitted law produced about 1.80x gain at full pan
  (5.11 dB). Authored pan positions are retained. Final stereo layer sums
  and workstation sums are linear rather than silently tanh-limited and
  attenuated by 0.55. Explicit nonlinear DSP blocks remain. Hosts must
  provide headroom; the standalone sum may exceed nominal full scale.
- Per-note program snapshots survive program edits, later drum hits and
  release. The 32-zone drum map resolves at most three overlapping layers
  into this voice; the checked selector and drum_note_on reject excess
  matches rather than truncate them. The compatibility selector returns
  an unpopulated program on overflow. No global program overwrite on drum
  hits. Default program contains one populated layer, not three copies.
- PCM uses the half-open SampleRegion and loop_enabled, exact frame-domain
  interpolation, forward/reverse one-shot playback or explicit looping,
  and ping-pong reflection without duplicate endpoints. Missing sample
  banks are silent, not substituted with a sine oscillator.
- Invalid/zero triggers, zone and envelope bounds, nonfinite rates, true
  modulo wrapping. The submitted reverse-trigger path read stale layer
  note data and began release at zero amplitude. Populated reverse-trigger
  zones are explicitly rejected until a correct armed-note lifecycle exists.
- No implicit 0.65 scaling or clipping of routed input. Existing per-layer
  channel selection is retained; it is not a true independent stereo
  processor. The mono layer model must be extended before promising
  stereo keymap or arbitrary stereo live-input parity.

## Remaining architecture gates

The official [K2000 overview](https://kurzweil.com/k2000/) describes
preset algorithm wiring, selectable DSP functions, standard three-layer
programs and up to 32 layers on the drum channel. The submitted code
does not yet establish all legal function/block combinations and exact
algorithm topologies. Several enumerated functions fall through to bypass
in incompatible slot evaluators. The standalone tests exercise numbered
default routes, not all documented block assignments. Next: construct a
document-derived algorithm/slot capability table and test impulse/signal
routing and individual function responses against it before exposing a
program editor.

Other known boundaries:
- Generated keymap waveforms are not the original multi-root samples.
  Secondary keymap/alternate selection, real stereo roots, natural sample
  envelopes, VTRIG programming, output pairs and several COMMON semantics
  remain partial or unimplemented. Global modulators are per note-slot,
  not truly shared across a keyboard channel. The 24-note allocator does
  not model hardware layer-level polyphony. A drum program cannot yet play
  more than three overlapping layers.
- The standalone K2000Voice bound is now 896 B to accommodate independent
  filter and PCM state. That bound is an assertion, not a measurement.
  The existing SynthRack 256 KiB limit is not changed. A rack adapter must
  measure state and use host-owned storage if required; do not force the
  submitted near-limit inline rack patch. Program snapshots add bounded
  memory to the standalone workstation, not SynthRack.
- No K2500/K2600 cascade or dynamic routing, original ROM, physical parity,
  program editor, Rust FFI or VCV Rack port is delivered by this PR.

## Verification

Retain existing envelope, FUN, algorithm-default, preset, drum and
allocator smoke tests. Add equal-power endpoint/energy, program retention,
checked overlapping zone capacity, PCM direction/loop and reverse-trigger
validation tests. The previous output-range check is replaced by a
finite/bounded signal check because native output is intentionally linear.
The original source and the primary patch's added module were compared
after trimming trailing whitespace and match. Independent float32 pan
arithmetic check passed (max squared-gain sum error 1.2e-7 over 201
positions). No Rust compiler was available in the review environment;
require no_std and full workspace CI before integration. The submitted
32-second render is a listening example, not a reference parity vector.
