# Named score controls and instrument state

The score has eight bounded control lanes alongside its six note lanes. A lane
addresses one visual parameter, one patch node parameter, or one tracker voice
parameter. Addresses use stable numeric parameter IDs and persistent node IDs;
editor labels and array positions are never addresses. The existing eight-macro
`SoundLock` and 336-byte SoundLink packet remain unchanged.

## Timing and lifetime

- **Rows** evaluates on the same swung row boundaries as ordinary visual
  automation, including rows with no notes. Empty cells hold the previous value.
- **Notes** follows an existing note lane's accepted notes, including probability,
  FILL, mute, nudge, and retriggers. An empty control cell on the next accepted
  note returns that parameter to its authored base. Rests retain the preceding
  lock, matching existing sound-lock lifetime. Trigger actions follow each actual
  ratchet pulse; scalar locks are not repeatedly restarted by ratchets.
- **Set** holds a value. **Ramp** reaches a value over a duration in quarter-note
  beats. **Base** immediately releases the overlay. **Trigger** articulates the
  addressed instrument. **Reset** resets that instrument's owned state.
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

## Supported native parameters

The DSP registry contains 91 stable IDs: Aquifer 16, Dual A/V 13, ANS 8, Jungle 8,
membrane 14, Beater 10, and native OPM/OPZ FM 22. These counts include output-gain
controls. Availability is checked against the actual target. For example,
sympathetic membrane excitation is available on the full patch membrane, not the
compact tracker membrane; Jungle controls do not enable a disabled converter or
change the selected grain algorithm. Attack geometry is labelled as taking effect
on the next strike.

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
use a newer project version so older applications reject unsupported music data.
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
