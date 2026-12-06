# Named score controls and instrument state

The score has eight bounded control lanes alongside its eight note lanes. A lane
addresses one visual parameter, one patch node parameter, or one tracker voice
parameter. Addresses use stable numeric parameter IDs and persistent node IDs;
editor labels and array positions are never addresses. Each note lane retains
its eight-macro `SoundLock`.

## Timing and lifetime

- **Rows** evaluates on the same swung row boundaries as ordinary visual
  automation, including rows with no notes. Empty cells hold the previous value.
- **Notes** follows an existing note lane's accepted notes, including probability,
  FILL, mute, nudge, and retriggers. An empty control cell on the next accepted
  note returns that parameter to its authored base unless an LFO is active.
  Rests retain the preceding lock, matching existing sound-lock lifetime. Trigger actions follow each actual
  ratchet pulse; scalar locks are not repeatedly restarted by ratchets.
- **Set** holds a value. **Ramp** reaches a value over a duration in quarter-note
  beats. **LFO** runs a repeating waveform from its event. **Base** immediately
  releases the overlay. **Trigger** articulates the addressed instrument. **Reset** resets that instrument's owned state.
- Ordinary pattern boundaries retain state for the same target. Reordering
  control columns retains the held value by target. Disabling or retargeting a
  lane releases the old target, including while paused. Restart resets score
  overlays and creates a new transport epoch. Starting at a cursor is a fresh
  audition; it does not reconstruct earlier feedback history.

The evaluator emits an affine overlay (`base * base_mix + offset`), allowing a
first ramp to begin at the authored value without copying that value into the
score. Saved configuration remains separate from runtime control. Existing CV
inputs continue to modulate the resulting parameter according to each module's
input semantics. Modifying the saved base is audible after its override releases.

Ramps are linear in the displayed native parameter units. Discrete FM register
values are rounded within valid register ranges. No implicit logarithmic pitch
glide or tempo synchronization is imposed. Events have audio-sample timestamps;
modules retain their own documented control rates (Aquifer physics uses 32 audio
frames per update).

## Tempo modulation JSON

A scalar control lane can start an LFO with a cell like this.

```json
{"op":"lfo","shape":"sine","beats":0.75,"centre":0.5,"depth":0.4,"phase":0.25}
```

`beats` is the period in quarter-note beats, greater than zero and no more than
256. `centre` and `depth` use the target's native units. Depth is the excursion
on either side of centre. Both endpoints must fit the target's range. `phase`
is the initial offset in turns, from −1 to 1. An LFO continues across empty cells
until Set, Ramp, Return, or a new LFO. A Ramp begins from the instantaneous LFO
value. The same target must stay enabled across pattern boundaries to retain the
LFO. Starting a new LFO cell restarts its phase.

Each entry in `instruments.lane_sweeps` is `null` or a sweep for the corresponding
audio lane. For example:

```json
{"bars":0.75,"phase":0.25,"shape":"saw_up","cutoff_hz":[1600,110],"level":[1,0.6]}
```

A bar is four quarter notes. `bars` accepts fractional periods from 1/16 to 32
bars, including 0.25, 0.5, 0.75, 0.375 for a dotted quarter, and 1/3 for a half-note
triplet. The Mixer has presets for these musical divisions. Use a JSON number
for a triplet, such as `0.33333333`. A sweep uses the transport beat and its phase
offset in turns. Supply `cutoff_hz` (20–20,000 Hz) and/or `level` (0–2) as endpoint
pairs. The original integer `bars` values retain their timing.

Both forms accept `triangle`, `sine`, `saw_up`, `saw_down` and `square`. The
default is `triangle` with phase 0. Triangle and sine start at the first endpoint
and reach the second halfway through. Saw up starts at the first and saw down
starts at the second. Square spends the first half at the second endpoint, the
second half at the first, and smooths each transition. At zero phase it starts
mid-transition.

## Supported native parameters

The DSP registry contains 220 stable IDs, including 16 Aquifer, 13 Dual A/V,
8 ANS, 8 Jungle, 14 membrane, 10 Beater, 22 native OPM/OPZ FM, and 6 Patch Studio
Delay controls, plus 12 ESQ-1 and 11 Disorder Resonator controls. These counts include output-gain controls where available.
The Delay IDs `0x890`–`0x895` set beats, milliseconds, feedback, tone, low cut
in Hz, and mix in that order. Availability is checked against the actual target.
For example, sympathetic membrane excitation is available on the full patch
membrane, not the compact tracker membrane; Jungle controls do not enable a disabled converter or
change the selected grain algorithm. Attack geometry is labelled as taking effect
on the next strike.

ESQ-1 IDs `0xB00`–`0xB0A` address cutoff, resonance, three waves, pan, glide,
DCA4, Wheel, Pedal and Pressure; `0xBFF` sets output gain. Both tracker voices
and polyphonic patch nodes accept these targets. Register values combine score
and morph contributions before rounding once; the three performance sources
remain fractional. [ESQ-1 mappings and patch ownership](ESQ1.md).

Disorder Resonator patch IDs `0xE00`–`0xE09` address centre frequency, coupling,
disorder, amplitude RT60, excitation position/width, pickup position/spacing,
external gain and strike level; `0xEFF` sets output gain. V/Oct transposes the
centre, while the four modulation inlets add CV offsets after score/morph
overlays. Trigger adds a strike to the existing body and Reset clears it;
strike level affects subsequent strikes. Scalar changes preserve the tail.
Topology and seed are saved editor settings rather than scalar targets.
Pickup movement uses the instrument's explicit 5 ms observation-weight smoothing;
initial setup and Reset adopt the requested pickups immediately.
[Ranges, stereo mapping and finite-model limits](DISORDER_RESONATOR.md).

Scalar updates operate on effective parameter copies. They do not reinstall a
patch graph or invoke the editor's voice-restarting Apply command. Same-family
S950 clock changes preserve converter phase and the held word. Native FM register
updates preserve the authored patch and use the chip's existing dirty-register
update path.

Row automation affects the current voice, including its release. When a new
attack retires that voice into optional spillover storage, the retired tail keeps
its last control overlay. Subsequent rows address the new primary voice. Action
pulses are not copied into tails, and a lane Reset clears its primary voice,
captured/kit playback, and retired tail without resetting other lanes.

Trigger means a normal strike for physical drums, a short excitation for Aquifer
and Dual A/V, and restarting the ANS scan while retaining its plate and oscillator
state. Reset is explicitly destructive for the addressed node or voice. Visual
controls support Reset but do not expose an undefined Trigger operation.

Whole synth programs, arbitrary shader source, ANS drawings, routing changes,
sample imports, and FFT/buffer configuration are not scalar automation targets.
Those require prepared-resource switching rather than compiling or rebuilding
assets on the audio callback. SoundLink and Heavy do not carry the extended
control program; Heavy rejects an enabled program rather than omitting it.

## Transport policy

Patch nodes default to **Free**, retaining existing autonomous playback. A node
in **Composition** suspends its internal simulation while stopped and fades its
audible return over four milliseconds. Resume continues the retained state with
a short fade in. It does not reset at every row or pattern. Internal feedback
between composition nodes retains raw values; signals leaving the suspended
system for free-running processors follow the output fade.

The suspended instrument's own resonator or feedback memory does not continue
decaying during that pause. Free downstream effects can ring out. A reset is a
separate instruction, and controlling one module does not make unrelated live or
free-running inputs reproducible.

## Format and real-time boundaries

Legacy projects load with empty controls and Free node policies. Extended scores
use project version 5 on save. Versions 1–4 retain their saved control data.
Short `patterns[].automation`, `patterns[].controls.lanes` and
`patterns[].controls.lanes[].cells` arrays are padded to 64, 8 and 64 entries
respectively. Padding supplies neutral automation, disabled columns with
`target: "none"`, and empty cells. Explicitly shortened arrays produce one
`--validate` info line each. Overlong arrays produce a named load error.

Known controls whose node was deleted remain saved and visibly unresolved; the
editor never transfers them to a replacement node. Node allocation reserves a
monotonic high-water mark, including orphaned IDs imported with score data.

All evaluator, overlay, and DSP execution storage is fixed capacity. There are no
per-sample strings, growing collections, graph compilations, locks, or new audio
callback allocations. UI commands continue to retain shared snapshots until the
audio thread releases them. The same evaluator and DSP paths serve native
playback and native WAV/stem export.

## Verification

Focused tests cover silent rows, swing, probability, nudges, ratchet action
deduplication, rest/return semantics, target reordering, paused binding edits,
state-preserving scalar updates, converter clock continuity, native FM restoration,
per-node resets, and composition pause/resume through feedback.

The app integration fixture saves and reloads a control score, installs it through
`AudioControl::SetPattern`, and compares 48,000 stereo frames at buffer sizes 1,
127 and 1024 with Float32 WAV export. It also checks that stalled presentation
does not change the audio or its fixed-rate visual snapshots.
