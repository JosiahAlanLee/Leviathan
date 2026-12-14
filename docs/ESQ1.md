# ESQ-1 Hybrid

ESQ-1 Hybrid is a native Leviathan instrument based on the supplied BSD-3-Clause
starter. It combines three 8-bit wavetable oscillators with an authored nonlinear
four-pole filter, four envelopes, three LFOs, and stereo pan. Its 32 waveforms are
generated from mathematical functions. It includes no Ensoniq wave ROM or factory
patch dump, and it is not a verified ESQ-1, ES5503, or CEM3379 emulator.

The tracker machine and the Patch Studio node share the synthesis engine. They
have different allocation and control interfaces:

| Interface | Patch ownership | Notes |
| --- | --- | --- |
| Tracker **ESQ1**, machine 34 | One full patch and saved performance-source settings shared by ESQ tracker lanes; each lane has its own eight macros and runtime voice state | A monophonic lane with the rack's existing retrigger/release-tail handling |
| Patch Studio **ESQ-1 Hybrid Synth** | An independent full patch and performance controls on each node | Eight rotating voices, allocated by successive gate attacks; release tails overlap |

Machine IDs 0–33 are unchanged. In particular, Digital Wave remains machine 19.
The starter's suggested ID 19 was obsolete by integration time.

For independent stages, see [ESQ-1 modules in Patch Studio](MODULAR_PATCH_STUDIO.md#esq-1-modules).

## Playing and editing

Select **ESQ1** in the lane machine selector, then open its patch editor in the
Voice deck. The editor exposes the complete 96-byte patch: oscillator tuning and
wave selections, three DCA levels and modulation routes, filter/pan, four
envelopes, three LFOs, and mode flags. Edits are staged until **Apply patch**.
**Revert draft** restores the applied settings; the editor also has its own
**Undo applied** and **Redo applied** controls.
The tracker editor changes the shared ESQ patch, so it affects every tracker lane
currently using ESQ. Patch Studio nodes keep independent patches.

Eight supplied patches are available:

| Preset | Starting point |
| --- | --- |
| Sizzly PULSE Bass | Pulse-based bass |
| AM Bell E-Piano | Amplitude-modulated struck tone |
| Torn Formant Sync | Oscillator synchronization |
| Curtis 3379 Brass Pad | Filtered brass/pad approximation |
| Guido 8-Bit Choir | Synthetic vocal waveform |
| Miami Sync Drum | Pitched sync percussion |
| ByteBus XCtrl Matrix | Modulation from the ByteBus word |
| Prime Octave Pluck | Plucked, octave-spaced oscillator mixture |

These names describe authored starting patches, not measurements or matches to
factory sounds. **Wheel**, **Pedal**, and **Pressure** are saved 0–1 modulation
source values in the editor and named control system. This change does not add a
physical MIDI-controller parser or MIDI polyphonic note allocator.

The example [esq1-demo.leviathan.json](../examples/esq1-demo.leviathan.json) combines
a tracker bass with a separately patched polyphonic response. Lane 2 supplies
gate/pitch while its own audio is muted; the node returns stereo audio to lane 4.
Its patch deltas and routing are recorded in the file's informational `_demo`
field. Saving through Leviathan retains the musical project but omits that extra
annotation.

## Tracker macros

The default macro vector is `[0.5, 0.2, 0, 0.5, 0.25, 0.5, 0.5, 0.5]`. These
values leave the full patch at its authored settings. **Macro depth** scales the
offsets; zero disables the macro alterations. Per-step machine and parameter
locks use the existing tracker workflow.

| Slot | Macro | Behavior at full macro depth |
| --- | --- | --- |
| 0 | Cutoff | A ±48-semitone offset around the authored filter setting |
| 1 | Reso | An offset from the authored resonance; neutral at 0.2 |
| 2 | Wave1 | Above 0.02, selects one of 32 oscillator-1 waves; zero retains the patch wave |
| 3 | Osc2Tune | A ±24-semitone offset around oscillator 2's authored tuning |
| 4 | XMod | Retains authored flags near 0.25; away from that neutral region selects normal, Sync, or AM |
| 5 | EnvMod | Scales modulation from 0× to 2× when the first filter slot selects ENV2 or the first oscillator-2 slot selects ENV1; neutral at 1×. Second modulation slots are unaffected. |
| 6 | Decay | A 0.25×–4× time multiplier for ENV2/ENV4's R2–R4 segments; neutral at 1× |
| 7 | LFO/Pan | Above center, increases LFO/pan modulation; the lower half adds no boost |

Wave and XMod selections require macro depth above 0.05. XMod's neutral region
is within 0.08 of 0.25; outside it, values below 0.34 clear Sync/AM, values from
0.34 up to but excluding 0.67 select Sync, and values at or above 0.67 select AM. These are deliberate macro
controls, not continuously interpolated hardware switches.

## Patch Studio ports and allocation

Add **ESQ-1 · 8-voice hybrid** from **+ Synths & Capture** (the inspector title is
**ESQ-1 Hybrid Synth**). Connect a gate and pitch source
and route its Stereo output to a lane return or other audio destination. At most
two ESQ nodes can exist in one graph, including bypassed nodes. Each reserves its
own eight-voice engine. Exceeding capacity rejects the graph before installation.

| Input | Behavior |
| --- | --- |
| Ext Audio | Stereo is averaged to mono **inside this node**, then enters the active voice's filter/DCA4/pan path. A gate/envelope must be active; merely connecting audio does not open it. |
| Gate | Hysteresis: attack above 2.5 V, release at or below 1.2 V. Attack voltage also sets normalized velocity as voltage/10, clamped to 0–1. Each attack allocates the next voice. |
| V/Oct | 0 V is MIDI note 60; 1 V raises pitch by an octave. Input is bounded to ±5 V. Pitch movement while held updates the current voice. |
| Cutoff CV | ±5 V contributes ±60 semitones of cutoff offset. |
| Sync / Wave | In tuning mode, ±5 V offsets oscillator 2 by ±35 semitones. In wave-scan mode, 0–10 V selects one of 32 oscillator-1 waves. |
| ByteBus | The byte maps to bipolar XCtrl: 0 → −1, 255 → +1. With no cable, XCtrl is neutral zero. Optional **B6/B7 modes** makes bits 6 and 7 override Sync and AM; this is off by default. |

| Output | Behavior |
| --- | --- |
| Stereo | Filtered, enveloped and panned sum of the eight voices, with bounded output saturation |
| Raw DOC | Pre-filter oscillator/DCA mixture, summed and saturated, duplicated to L/R; this tap is intentionally mono |
| Env2 CV | Envelope 2 of the most recently allocated voice, multiplied by 5 V; bipolar envelope settings can make it negative |

The node accepts the existing named Trigger/Reset actions and transport run
modes. A trigger can retrigger a held gate; reset clears its synthesis history.
Stable node IDs retain voice state through layout and parameter edits. Removal,
type changes, bypass transitions, and explicit reset clear the corresponding
engine. A failed graph install leaves the current graph and voice states intact.

This is successive-gate polyphony. The node does not expose eight independent
gate/pitch pairs, and a held gate does not repeatedly allocate voices. **Mono**
uses one voice instead of rotating through the pool. **Cycle** means finish
ENV4 after gate-off; it does not loop the envelope indefinitely.

## Named controls and morphs

The same keys target either an ESQ tracker lane or an ESQ node. Register values
combine score and morph contributions before rounding once. Wheel, Pedal, and
Pressure retain their fractional values. These controls overlay the saved patch
without rewriting it; tracker macros then offset that resolved patch.

| Key | ID | Range |
| --- | --- | --- |
| `esq1.cutoff` | `0xB00` | 0–127 |
| `esq1.resonance` | `0xB01` | 0–31 |
| `esq1.wave1` / `wave2` / `wave3` | `0xB02`–`0xB04` | 0–31 |
| `esq1.pan` | `0xB05` | 0–15; 8 is exact center |
| `esq1.glide` | `0xB06` | 0–63 |
| `esq1.dca4` | `0xB07` | 0–63 |
| `esq1.wheel` / `pedal` / `pressure` | `0xB08`–`0xB0A` | 0–1 |
| `esq1.output_gain` | `0xBFF` | 0–2 |

The CLI parity report groups these targets as `voice_esq1`. The other full-patch
registers are editable and saved, but do not each receive a new named control ID.

## Stereo, compatibility and resource boundaries

Pan register 8 produces equal left/right gains. Deterministic per-card variation
affects filter tuning only; it does not introduce hidden pan bias. Authored pan
modulation can still move a preset away from center. The tracker path preserves
ESQ stereo through both live rendering and retired release tails. Lane mixer pan
continues to act on the resulting stereo pair.

The Ext Audio mono conversion and Raw DOC mono tap are confined to the new node.
They do not fold the source lane, other nodes, or the master bus to mono.
Overlapping polyphonic notes can increase level, and the polyphonic node's summed
output has its own saturation. Its output is therefore not numerically identical
to a single tracker lane at the same mixer level.

Older project files default the new instrument settings. Invalid patches,
nonfinite controls and out-of-range saved values are rejected before installation;
they are not silently clamped into a different saved patch. Native playback,
preview, WAV and stem export use the same settings. The new control message is
`AudioCommand::SetEsq1`; no new keyboard shortcut is introduced.

The DSP remains `no_std` with fixed-capacity state and no allocation, locks or I/O
in its render path. The patch is 96 bytes; the 32 × 256 signed-byte waveform bank
is one shared 8,192-byte static table. The compact tracker voice remains within
its 256-byte assertion and the rack retains its existing 360 KiB compile-time
budget. Polyphonic engines live in Patch Studio state, not in every tracker lane.

Measured on the local 64-bit Linux build: `Esq1LaneVoice` is 160 bytes,
`Esq1PolySynth` is 1,252 bytes, `SynthRack` is 322,688 bytes (315.125 KiB), and
`PatchState` is 430,200 bytes (420.117 KiB). The two polyphonic slots account for
2,504 bytes of that patch state. The rack is 45,952 bytes below its existing
360 KiB limit. These are structure sizes, not a complete process-memory or
real-time performance measurement.

## Corrections to the starter and verification

Integration corrects center-pan bias, zero-velocity attacks, missing oscillator
updates below the authored chip clock, envelope-release overshoot, nonfinite
input poisoning, cross-LFO modulation reading partially updated/zero state, and
ungated external-audio/oscillator leakage. All four envelopes keep a poly voice
alive long enough for an Env2 CV release to finish. Mode bits and register ranges
are checked, and low-rate rendering can execute multiple oscillator updates per
host sample. Pitch arithmetic was also tightened to reduce interval error.

Focused regressions cover those cases, preset rendering, performance-source
response, packed state bounds, named-control scope/quantization, graph capacity,
node ownership/reset behavior, and live-versus-export equality after a project
round trip. The latter exercises both the tracker and polyphonic node at every
supported native export rate, with audible master and stem output.

Hardware comparison, calibrated analog filter behavior, original ROM waveform
matching and complete ES5503 register emulation remain unestablished. The model
retains an authored 26,315.79 Hz oscillator update clock; this is not a claim that
all ESQ-1 oscillator timing or multiplexing has been reproduced.

**Heavy/hvcc does not yet implement this voice.** Heavy preflight identifies an
ESQ lane or used step override before writing output. Use native WAV/stem export
for these projects. The earlier Heavy processor-parity work does not supply this
new oscillator/filter/envelope engine.

See [CLEANROOM.md](../CLEANROOM.md) for source boundaries and provenance.

## Integration verification

The integration was rebased onto main `0613e37`, preserving the tempo-synced
Delay node and subsequent Droid regression additions. The four required local
Linux gates passed with no compiler warnings: core and DSP without default
features, the full workspace/all-target build, and the workspace test suite.
The test run used hvcc 0.17.3 and a C++ compiler with
`LEVIATHAN_REQUIRE_HEAVY_TESTS=1`, so the existing generated Heavy processing and
complete-score checks executed rather than skipping for missing tools.

The native desktop workflow was exercised with the built application: load the
demo, choose presets, edit registers and performance sources, Apply/Revert,
Undo/Redo, save/open/save, create a second independent polyphonic node, connect
gate/pitch/ByteBus/stereo output, and run transport with active meters. The saved
project compared equal after reopening, including the independent node patch
and its optional mode flags. Both application runs shut down cleanly.

The workflow also exposed an existing Space-key collision: a focused transpose
button could change a note when starting transport. Transport now claims Space
before focused buttons handle it, while text fields and open menus retain their
input. A regression exercises the actual +1 button, play/stop and Shift+Space,
unchanged notes/history, numeric entry, and one/two-pass egui rendering.

That GUI run used Xvfb, software graphics and a virtual PulseAudio sink. Timing
misses were observed in that environment. It verifies application interaction
and routing, but does not qualify physical-interface latency, audible quality,
or reliability for a live performance. Cross-platform results are recorded on
the pull request's CI checks.
