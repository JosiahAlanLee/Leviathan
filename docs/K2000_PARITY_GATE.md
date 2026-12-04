# K2000 parity gate: layer allocation and algorithm structure

Stacked on #110's standalone kernel; no changes to the existing rack
machines, application projects, or Gorgon. This gate targets the K2000
rather than K2500/K2600 cascade/dynamic V.A.S.T.

## Behavioral sources

- [Kurzweil K2000 support](https://kurzweil.com/k2000/), Program Mode /
  96/192 oscillators and Voice Stealer FAQs: mono keymap layers consume
  individual voices, stereo costs two, and DSP-generated oscillators do
  not independently consume sample voices. Held notes, pedal-held
  notes, release, amplitude and low-key priority influence stealing.
- [K2000 Musician's Guide](https://www.notice-facile.com/en/manual/3029221/kurzweil%2Bk2000),
  chapters 14 and 26: function-block widths and fixed routing, PANNER
  internal-wire control, split amp and mixer pad semantics, LPCLIP,
  SW+DST and AMP MOD OSC behavior.
- [K2000 Service Manual, glossary](https://www.manualslib.com/manual/728715/Kurzweil-K2000.html?page=12):
  24 allocated voices; one sample layer costs one mono voice.

No firmware or waveform ROM was used. The complete original algorithm
diagram pages could not all be retrieved in a reliable visual form;
textual chart groups and detailed DSP descriptions support this gate,
but are not sufficient to certify all individual routing diagrams.

## Layer allocation

`k2000::layers::LayerPool<24>` is a new standalone host-owned pool with
one mono layer per slot. It accepts standard programs and all 32 drum
zones; a three-layer note uses three slots, not one. Key/velocity and
enable conditions are resolved before spending a slot; opaque zones
terminate traversal after a successful match. It reports started,
stolen and capacity-dropped layers, preserves each allocated layer's
program snapshot, and does not evict a layer started in the same hit.
The old note-slot workstation remains available, but is not the
hardware-budget allocator. Pedal transitions latch only already-held
layers; released voices are chosen ahead of pedal-held or physically
held voices, with bounded level/key bonuses and deterministic age
tie-breaking. This is a documented-priority approximation, not the
exact Kurzweil stealer.

The single-channel pool explicitly rejects stereo keymaps and COMMON
GLOBALS, MONOPHONIC, LEGATO and PORTAMENTO, pending correct implementation
of their shared state and note lifecycle. Unsupported programs cannot
partially change existing voices. A zero-velocity note-on is a note-off;
note-off releases all held layers of the corresponding key. The pool
currently reuses the three-layer voice internally for a single active
layer; a later compact state extraction can reduce storage without
changing allocation semantics. It is not allocated in SynthRack.

## Algorithm constraints and corrections

`k2000::layout::layout` enumerates F1–F4 roles for all 31 algorithm
numbers. It distinguishes continuation pages of multi-control blocks,
single-stage filters and oscillators, the specialized resonance group,
two-wire mixers, fixed PANNER and split AMP, and the fixed hard-sync
oscillators. Validation rejects a function that cannot execute in its
assigned evaluator, rather than silently treating it as NONE.
`K2000Program::is_valid` checks populated layers; the renderer also
guards direct invalid layouts. Some broad single-slot categories remain
supersets of hardware-specific assignments. This is a renderer
capability table informed by the chart groups, not a complete hardware
legality table. A future editor must not label all entries hardware-
verified. The authored drum snare now uses a legal two-stage bandpass
block rather than the previously bypassed assignment.

Directly documented corrections:
- PANNER no longer makes fixed output panning respond to MIDI pan, and
  applies its own F3 pad. Wire placement remains defined by OUTPUT.
- Final two-wire mixer pad affects only the lower input; ordinary AMP
  pads its input. x AMP is multiplication without a hidden doubling,
  + AMP sums the wires, ! AMP applies the fixed .25 shaper to their sum.
  BAL AMP uses F3 pad rather than an extra F4 pad; exact internal
  balance curve and pad placement still require hardware comparison.
- LPCLIP multiplies input by four before clipping and lowpass.
- SW+DST wraps the input/saw sum, squares it and subtracts 3/8.
- AMP MOD OSC retains the original input in addition to the modulated
  component. Exact fixed-point saturation and coefficient scaling
  remain unmeasured.
- Key-dependent layer enable reads incoming note/velocity, not stale
  runtime note data.

## Acceptance and remaining work

Tests exercise slot roles for all numbered macro routes, authored
programs, fixed/continuation rejection, three-layer allocation and
32-zone capacity, opaque/velocity handling, deterministic release
stealing, sostenuto event order, documented final mixer arithmetic and
fixed output panning. The first #110 gate is still a dependency; this
branch requires its own no_std and workspace CI. No local Rust compiler
is available, so none of the new Rust tests is claimed to have run.

Still required for the explicit parity target:
1. Complete chart-by-chart wiring and legal function-set transcription,
   with independent signal/impulse vectors for every route and block.
2. True stereo sample layers consuming two slots, complete root maps,
   loop/natural envelope and alternate sample behavior.
3. Channel-wide shared globals, full COMMON/pedal/trigger semantics and
   layer-level polyphony across MIDI channels.
4. Documented control units/ranges and actual FUN transfer equations;
   replace placeholder/random/approximate behaviors where documentation
   supports a correction. Physical rate, quantization and filter/shaper
   behavior need measured reference signals.
5. Program editor, native rack/export adapter and versioned C ABI for
   Vastish only after these kernel gates; K2500/K2600 are subsequent
   model-specific expansions.

Hardware parity has not been established. The new layer pool is an
increment toward that target, not a change in the definition of parity.
