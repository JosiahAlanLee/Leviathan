# CZPD explicit eight-stage tones

The optional [CZ-5000 extension](CZ5000.md) adds a full Tone B, coherent
step-macro overlays and stereo chorus without replacing these programs or
changing the default engine. Patch Studio also has a separate two-core node.

The opt-in integer chip path now supports a separate explicit tone renderer.
Each oscillator line has its own eight rate/level stages for DCO, DCW and DCA,
with independent sustain/end positions. The controller programs the uPD933
registers and advances stages from RQ completion interrupts, at the native
40 kHz chip rate. Equal-level intermediate stages still complete on a native
sample. Gate-off before or at sustain jumps to the following release stage;
one-shot envelopes with no sustain continue their programmed sequence.

Rack API:
- `set_cz_lane_tone(lane, Some(tone))` selects a tone and enables chip mode.
- `load_cz_lane_sysex(lane, bytes)` accepts the submitted 263/264-byte REQUEST 1
  compatibility layout, low nibble first; an invalid lane or frame returns an error.
- `set_cz_lane_tone(lane, None)` restores the previously reviewed chip macro
  voice. Disabling chip mode restores the original float renderer.
- Changing tone while a CZ note is held resets and re-arms that lane's gate.
  This is not a seamless crossfade. Tone selection survives rack voice resets.

Existing project files, default voicing and the previous macro implementation
are unchanged. Explicit tones own their waveform, modulation, detune, vibrato
and envelopes; ordinary macro controls do not override them. This is a rack
API, not a persisted project field, envelope editor or MIDI SysEx receiver.
The six included patches are authored factory-style examples, not authenticated
Casio factory dumps.

## Validation limits

Preserve raw imported 7-bit rate/level codes rather than round-trip through
the panel approximation. The encoder reconstructs derived fields and direction
and is not a byte-for-byte archival roundtrip. Imported tone level/velocity,
key-follow and vibrato curves, the panel mappings and all SysEx offsets
still need independent documentation and real CZ verification. CZ-1
model-specific extended tone/velocity fields are not implemented.

Review gates: native-sample IRQ progression (including zero deltas and
simultaneous sources), early release, one-shot completion, held gate tone
replacement, raw SysEx fixture tests from physical instruments, all six
curves, output levels, CPU, and live/offline parity. Preserve the previous
PR's reconstruction filter and BSD attribution.

A full editor should provide six editable rate/level graphs and sustain/end
markers, not collapse the envelopes into ADSR macros. Add versioned project
storage, undo, locks/automation policy and export parity in a separate change
before presenting this as a user-facing CZ editor.
