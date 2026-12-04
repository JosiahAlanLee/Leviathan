# K2000 channel-global modulation gate

This follows #111 and uses its host-owned LayerPool, not the older
24-note-slot workstation or the current tracker VAST machines.

## Documented behavior

The K2000 Musician's Guide, COMMON page (6-24), LFO and ASR pages
(6-29–6-31) distinguishes local modulators, which start per note, from
GLFO2, GASR2, GFUN2 and GFUN4, which run when a program is selected
and are shared by all its layers and notes. An ASR with ON as its global
trigger starts without a note. See the [K2000 owner's manual](https://www.midimanuals.com/manuals/kurzweil/k2000/owners_manual/k2000ownersmanual.pdf#page=66)
and [K2000 series guide](https://www.midimanuals.com/manuals/kurzweil/k2000/series_musicians_guide/k2000_series_musicians_guide.pdf#page=71).
The K2600 retains these distinctions but is a separate model target.

## API and timing

Select a program with LayerPool::select_program before rendering idle
frames; note_on also selects its global definition if needed. The pool
owns one shared oscillator, ASR and FUN state, advancing once per audio
frame even when no layers sound. Each active layer receives the same
snapshot; local LFO1, ASR1, FUN1 and FUN3 remain per-layer and are not
substituted by the global state. FUN2 then FUN4 execute at the existing
50 Hz model control rate, allowing FUN4 to consume the newly computed
FUN2. Feedback into the rate/trigger uses the previously available
control value. GRand state is updated once per shared control tick.
There is no allocation or synchronization primitive in the render path.

The submitted program structure redundantly stores global definitions in
each layer. The pool requires identical global definitions for populated
layers and rejects note-local inputs in those global definitions; it
does not silently select one layer's differing settings. Identical
definitions retain phase, including repeated note_on. A changed
definition is rejected with GlobalsBusy while any prior global layer
sounds (including release), rather than replacing its modulation. Panic
clears voices and permits selecting a different definition. This is a
single-channel transition policy, not a complete model of hardware
program-change behavior. A later program-bank host should own multiple
program contexts for overlapping release tails and explicit reselection.

ASR zero delay/attack/release no longer impose arbitrary minimum times.
Tests distinguish Normal, Hold and Repeat under zero duration; a zero
attack/release repeat alternates endpoints on successive frames. Actual
hardware control-rate discretization and nonzero timing curves remain
to be measured.

## Verification and limitations

Tests exercise pre-note advancement, two simultaneous notes across
multiple layers, shared output snapshots, sequential global FUNs,
invalid local-source definitions and program-definition changes while
notes sound. The earlier 24-layer budget, drum map and stealing tests
remain. Rust tests have not run locally. The parent #111 is a dependency;
CI must cover the complete stack. The global state and existing
approximate FUN transfer equations are not measured hardware parity.

Remaining K2000 work includes exact global-source eligibility,
program-change lifecycle, monophonic note priority, legato and portamento,
stereo sample layers, accurate keymaps and VTRIGs, exhaustive algorithm
wiring/function legality and physical control/DSP measurements.
The old standalone workstation path still has its original per-note
global approximation; use LayerPool for this shared-global behavior.
K2600 Dynamic V.A.S.T. should build on verified primitives rather than
replace the K2000 model. No rack/editor/FFI integration in this gate.
