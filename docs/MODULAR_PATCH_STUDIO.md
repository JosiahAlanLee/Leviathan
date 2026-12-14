# Modular Patch Studio

This integration combines the supplied editor and runtime archives in one change.
It retains the tracker on the left and a patching workspace on the right, with a
shared graph runtime for live audio and native WAV export. Runtime admission
limits which saved modules can execute.
This remains a review candidate, with the measured spectral callback budget and
other open gates recorded in [the review](MODULAR_STUDIO_REVIEW.md).
The subsequent [Séance processing review](SEANCE_PROCESSING_REVIEW.md) records
the bounded scheduler, exact latency, bypass semantics and callback measurements.

## Workspace and project files

- `leviathan-app --catalog --section patch` lists every module the palette adds: its
  menu, label, saved JSON with the palette's settings, and numbered input and output
  ports with their signal kinds. It also lists the cable endpoints, the lane return
  modes, and the node and cable limits.
- **F8** cycles hidden, split, and detached layouts; **Shift+F8** toggles the detached
  patching window. Both shortcuts work with either native window focused, while
  text fields and popups retain keyboard input. Android embeds the patching surface rather than opening another
  OS viewport.
- **Fit patch** shows the whole graph. **−/+** zoom; the percentage button restores
  **100%**. **Focus selected** centers a selected module at a readable wiring scale.
  Drag an empty area or scroll to pan; Ctrl+wheel or a touchpad pinch zooms.
  Fit is an overview: use 100% or Focus selected to work with small ports.
- Drag the horizontal separator between canvas and inspector to change their
  heights. Parameter controls wrap within the inspector width, so selecting a
  module does not push the tracker divider. Pan/zoom/focus and divider positions
  are UI state; navigating the view does not change the audio graph or saved node positions.
- The toolbar, cable canvas, module inspector, starter patches, node positions,
  bypass state, layout, and enable state are saved in version 1 of `patch_studio`.
- Earlier projects load with an empty graph. Structural validation rejects bad
  endpoints, node IDs, incompatible signals, duplicate cables, multiple gate/bus
  writers, non-finite/out-of-range parameters, and resource overflow.
- Loading an enabled graph outside the runnable subset preserves its nodes as a
  disabled draft and displays a reason. Invalid live edits also disable graph
  execution. Transport Reset does not clear an unresolved runtime rejection.
- Each stereo Séance node has four expander positions and at most two Freeze
  processors. Freeze memory belongs to its physical expander position; removing
  another Freeze does not transfer that processor's held spectrum.
- Séance shows its exact latency at the current audio rate. Its Dry/Wet and
  Bypass retain the same delay on both channels. Bypass keeps spectral processing
  and Freeze state running, with the same CPU cost; parallel graph paths are not
  automatically aligned.

## Signal and audio behavior

The tracker completes its lane source pass first, including immediate lane-to-lane
source taps. The graph reads stereo lane audio before the lane insert and fader,
and can replace the lane source. Each final lane stream then passes through its
own stereo insert exactly once, followed by fader, pan, sends, capture, and stems.
Existing gain/pan smoothing is applied once. The explicit AUX return enters the
master directly and does not pass through a lane insert.

Legacy immediate lane-to-lane taps retain their source fader/pan, but are now
before the source lane's insert. A graph return does not retroactively alter a
tap already consumed by a legacy downstream lane. Put an insert on the destination
lane when that routed audio needs processing. This changes existing patches that
relied on source-lane inserts coloring a patch or lane-to-lane tap; see
[the DSP integrity corrections](DSP_INTEGRITY_REVIEW_FIXES.md).

Graph audio paths preserve independent left and right samples. The exceptions are
explicit processor choices, described in their inspectors:

- ADC/control inputs average `(L+R)/2` to derive one scalar or byte. Their generated
  scalar audio is duplicated to both channels.
- The CRT 13-inch model averages stereo to mono; the CRT 20-inch model deliberately
  crossfeeds 22 percent of each channel into the other.
- DAC-stage audio stays stereo, while its separate Word output encodes `(L+R)/2`.
- Bessel Membrane explicitly outputs its center pickup on the left and rim pickup
  on the right. Its separate Center/Rim outputs are dual mono; the Excite input
  averages `(L+R)/2`. Beater audio and its separate transient output are dual mono.
- ESQ-1 Hybrid averages Ext Audio to mono inside its gated filter/DCA/pan path;
  its Raw DOC tap is dual mono, while its Stereo output preserves the authored
  pan. Each node has an independent full patch and eight rotating voices, with
  at most two nodes per graph. [ESQ-1 ports, controls and limits](ESQ1.md).

Pitch, gate, gate-retrigger and lane ByteBus overrides are applied one sample after
the graph produces them. A gate override owns its retrigger events, so the original
destination lane's pattern cannot create unrelated attacks. Direct tracker gate
connections preserve held-note retriggers for K2000, PVX and ESQ-1 instruments.

Every compiler-marked feedback cable reads the previous graph frame. Stable node
IDs determine execution tie-breaking and state ownership; moving a node in the
saved array does not reset it or change the selected feedback delay.

A connected tracker ByteBus remains connected and holds its word while stopped,
with its clock low. Auto clock selection does not fall back to an internal clock
on stop. Explicit internal clocks continue independently.

## Delay

Patch stereo **In** (port 0) to the source and **Out** (port 0) to its destination.
**Send CV** (input 1) scales what enters the line from 0 to 10 V. An unpatched
jack passes the full input. A tracker lane's velocity or gate can control
which hits feed the line, while existing repeats continue to ring.

```json
{"type":"delay","params":{"beats":0.333333333,"feedback":0.45,"tone":0.3}}
```

| Field | Range or choices | Default | Patch control |
| --- | --- | --- | --- |
| `time_mode` | `beats`, `ms` | `beats` | |
| `beats` | 1/32–16 quarter-note beats | 0.75 | `0x890` |
| `ms` | 1–4000 milliseconds | 250 | `0x891` |
| `feedback` | 0–0.98 | 0.35 | `0x892` |
| `tone` | 0–1 | 0.5 | `0x893` |
| `low_cut_hz` | 20–2000 Hz | 20 | `0x894` |
| `mix` | 0 dry to 1 wet | 1 | `0x895` |
| `ping_pong` | Boolean | false | |

An eighth-note triplet is 1/3 beat, a quarter-note triplet is 2/3, and a
half-note triplet is 4/3. The division menu also includes dotted notes and a
four-beat bar. The inspector shows the time in milliseconds. The runtime
limits each line to four seconds, and the inspector, `--validate`, and
`--inspect` report when the authored time exceeds that limit at the project
tempo.

A delay uses a fractional all-pass tap and crossfades stationary taps over 30 ms
when the time changes. The first tap is at unity. Feedback applies to each
subsequent pass through the line. Tone sets a logarithmic low-pass cutoff from
about 300 Hz to 19.2 kHz and bypasses the filter at 1. Low cut bypasses the
high-pass at 20 Hz. Both filters sit after the read, so the first repeat is
already darker than the input and repeat k has passed through them k times.
To set how loud the repeats are against the source, follow the Delay with a
VCA or use the return level. Ping-pong averages the two input channels into
the left side and alternates the repeats. Stereo remains independent with
ping-pong off.

Up to four Delay nodes share the patch. Each owns its line across unrelated
edits. Transport restart or Reset clears it, and an export tail lets it ring.
The [triplet demo](../examples/delay-triplets-demo.leviathan.json) sends dark
eighth-note triplets and ping-pong quarter-note triplets to AUX through
separate Probe nodes.

## ESQ-1 modules

Use **+ ESQ-1** for individual stages. The complete eight-voice [Hybrid Synth](ESQ1.md)
stays under **+ Synths & Capture**. These stages use the same procedural waves
and DSP as the Leviathan voice. They do not consume either full-synth slot.

| Module | Patching |
| --- | --- |
| Oscillators + DCA 1–3 | Free-running, 0 V = C4, 1 V/oct. A rising Reset restarts the bank. Mix includes levels and AM. OSC1–3 are pre-DCA taps. Sync resets OSC2 when OSC1 wraps. AM replaces direct OSC1 and OSC2 with their product through DCA2. |
| Filter | Independent nonlinear four-pole low-pass on each side. Cutoff tracks 1 V/oct. Resonance adds 0.1/V. |
| Envelope | Gate starts three signed levels and falling gate releases to zero. Velocity is sampled at attack (default 10 V). Key CV controls decay at 1 V/oct. Output spans ±10 V. |
| LFO | ±5 V output. Trigger restarts the depth ramp and optionally the phase. Rate CV scales at 1 V/oct (±6 octaves), including ramp speed. Depth CV pushes the current depth toward full at +10 V. |
| DCA4 + Pan | Unpatched envelope is open. 0–10 V scales gain, negative CV closes it. ±5 V offsets pan by ±1. The ESQ equal-power law attenuates both channels by about 3 dB at centre. Hard pan silences the opposite side without summing channels. |

For a playable patch, connect lane pitch to the bank and lane gate to the envelope.
Route Mix through Filter into DCA4, connect the envelope to DCA4's Envelope CV
and send DCA4 to Master Aux Return. Try the LFO on Pan CV or send OSC2 through
an Ion drive on a separate path.

Bank presets supply oscillator and DCA registers plus sync and AM. Assign Mod A
and B to source names used in the register editor (defaults ENV1 and LFO1).
Each jack maps ±10 V to ±1. Inputs assigned to the same source add and clamp.
Unwired sources contribute zero, including XCtrl. There are no implicit links to
other modules, the tracker program or the ByteBus.

## Ion modules

The **+ Ion** menu adds five modules built from the [Ion](ION.md) engine's own
DSP. Hardware parity has not been established.

| Module | Inputs | Outputs |
| --- | --- | --- |
| Ion Filter | Audio In, Cutoff V/Oct, Resonance CV | Audio |
| Ion Oscillators | V/Oct, FM CV, Shape CV | Osc 1, Osc 2, Osc 3, Ring |
| Ion Drive | Stereo in, Drive CV | Stereo |
| Ion Envelope | Gate, Velocity CV | Envelope |
| Ion LFO | Rate V/Oct, Reset | Sine, Cosine, Triangle, Cos Triangle, Saw, Cos Saw, Square, Cos Square |

- **Filter:** all 20 Ion filter types (low-, band- and high-pass, phase warp, four
  combs, three vocal formants, band limit), one filter per channel. Cutoff CV is
  1 V/oct and resonance CV adds V/10. Up to four per patch, including bypassed
  ones: each holds about 16 KB of comb delay, set aside with the patch.
- **Oscillators:** the Ion's three oscillators with their sync and FM routings;
  0 V is C4. FM CV adds V/10 to the FM amount and Shape CV adds V/5 to every
  oscillator's shape. Outputs are mono on both channels.
- **Drive:** compressor, RMS limiter, tube overdrive, distortion, tube amp and
  fuzz; Drive CV adds V/10.
- **Envelope:** the Ion's five-stage curved envelope, 0–10 V. Gate opens it and
  its falling edge starts the release; Velocity CV is 0–10 V and unpatched plays
  full velocity. Gate takes gate sources (lane gates, the transport clock), not
  CV.
- **LFO:** eight shapes at ±5 V in quadrature pairs. Rate CV is 1 V/oct; a rising
  edge on Reset restarts the cycle.

Their enum settings are saved by table index (`ion_lane`); an unknown filter
index fails the patch check. Control lanes don't reach these modules yet.

## Coda Vowel

**Coda Vowel** (under **+ Synths & Capture**, with a starter patch under
**Starter Patches**) is a source-filter model loosely based on sperm whale sound
production, after Beguš et al. on vowel- and diphthong-like patterns in codas
(*Open Mind* 9, 2025; *Proc. R. Soc. B* 293, 2026; *R. Soc. Open Sci.* 13, 2026).
Biological and hydrophone parity have not been established.

- **Source:** each Strike fires one phonic-lip click, or a whole coda in one of
  three rhythms (1+1+3, 5R regular, 9i decelerating) spread over the coda
  duration.
- **Distal air sac:** two resonant modes set by the sac length (2–5 cm) and a
  vowel morph from a single-formant *a* to a two-formant *i*, with formant
  anchors for five recorded whales. A diphthong setting glides the sac length
  across a coda, and coarticulation slews between vowels.
- **Spermaceti organ:** a feedback delay at the inter-pulse interval (1.5–6 ms)
  turns each click into a train of echoes; first-pulse isolation removes them.
- **Time stretch** (1–16×, default 8×) slows everything down, bringing the
  whale's 3.5–8 kHz formants into the 450–1000 Hz vocal range and the echo
  spacing to about 25 ms. V/Oct transposes formants and echo spacing together
  (0 V = C4). The delay holds 170 ms, so extreme stretch at low pitch clamps the
  echo spacing.

| Inputs | Outputs |
| --- | --- |
| V/Oct, Strike (Gate), Excite L/R (Audio), Velocity, Vowel CV, Sac Len CV, Stretch CV, Reset (Gate) | Stereo, Distal Sac (the sac alone, before the echoes), Envelope (0–10 V) |

Velocity is 0–10 V and full when unpatched; Vowel CV adds 0.1 per volt, Sac
Len CV 0.3 cm per volt and Stretch CV 0.8× per volt. Excite L/R plays external
audio through the sac and the echoes. The stereo spread comes from offset echo
taps, and below about 200 Hz the side is folded towards mono so the low end
stays centred. A patch holds up to two Coda Vowel modules (about 33 KB of delay
each), and control lanes reach all of its settings (IDs `0xF00`–`0xF0C`, output
gain `0xFFF`).

## Engines, storage, and export

K2000 graph instruments reuse the reviewed `MultiChannelPool<24>` and its mono/poly
lifecycle. PVX, Genesis DAC/board, CRT, and DAC-stage nodes reuse the existing
processors. Bessel Membrane and Beater Impulse add native modal/transient
percussion and the Beater → Bessel starter patch. Up to four full membranes are
admitted, including bypassed nodes; state belongs to stable node IDs. See
[the percussion review](PERCUSSION_REVIEW.md) for controls and limits. ByteBusLab nodes remain behavioral candidates separate from the
tracker's native Register/Counter/BBUS implementations. No hardware or complete
Rack reference equivalence is claimed.

The host creates two K2000 pools, two CRT slots, and two stereo spectral slots
(four independent mono rows), plus four full membrane voices during setup. Node edits reuse that storage. The
isolated allocation probe and its limits are documented in the review.

Native WAV export uses the same host/runtime as live audio. Lane stems include
graph lane returns; the explicit AUX return belongs to the master mix and has no
separate AUX stem. An AUX-only patch therefore cannot be reconstructed by summing
only the lane stems. Existing shared effect/master processing still applies.
Heavy/Pure Data export rejects an enabled nonempty graph rather than omitting it.

## Explicitly unavailable runtime paths

| Saved node or connection | Current behavior |
| --- | --- |
| OtisCapture graph node | Disabled draft; needs bounded immutable stereo capture generations shared by live and offline rendering. |
| Standalone ES5505 graph node | Disabled draft; existing OTIS/ES5505 features remain separate. |
| Fan graph node | Disabled draft; the submitted port catalog does not expose a working 32-channel mux/demux. |
| K2000/PVX external audio inputs | Rejected; these graph instruments currently use internal/keymap sources. |
| FILL rail | Rejected until the graph host supplies the actual FILL state. |
| Lookup Jump bit other than 0 | Rejected because the current JUMP input is a scalar gate. The inspector offers a bit-zero repair. |

These limits are admission errors, not silent substitutions. A disabled draft can
retain unavailable modules for later work. Structural limits still apply to drafts.

## Verification

Run the repository's four gates:

```sh
cargo check -p leviathan-core --no-default-features
cargo check -p leviathan-dsp --no-default-features
cargo build --workspace --all-targets
cargo test --workspace
```

The added tests cover parameter validation and project persistence, real bypass
clicks, large-coordinate canvas bounds, Density arithmetic, Freeze state identity,
stereo separation, explicit delayed feedback, stable node ordering, stopped clock
ownership, held-gate retriggers, rejected loads, legacy routing equivalence,
live/WAV equality, lane stems, and Heavy export rejection.

The isolated probe has its own manifest so its instrumentation dependency does not
enter the application workspace:

```sh
cargo run --manifest-path tools/modular-runtime-probe/Cargo.toml --release
cargo run --manifest-path tools/modular-runtime-probe/Cargo.toml --release -- setup-2m
```

Passing unit tests and isolated graph timing does not establish Android deadlines,
physical audio-device behavior, full spectral latency compensation, or hardware
reference conformance. See the review for the concrete remaining gate.
