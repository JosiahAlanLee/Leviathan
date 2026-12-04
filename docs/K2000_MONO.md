# K2000 monophonic lifecycle gate

This is the next standalone K2000 parity increment after the layer-pool
and shared-global gates (#111 and #112). It adds a fixed-storage
single-channel monophonic host, without changing current tracker
machines, projects, Rack, FFI, or K2600 code.

## Documented behavior and units

The K2000 Musician's Guide, Program Editor COMMON page, printed pp.
6-22–6-23, defines Monophonic, Legato Play, Portamento, Portamento Rate
and Attack Portamento. See [COMMON page](https://www.manualslib.com/manual/399250/Kurzweil-K2000-Musicians-Guide.html?page=64)
and [Legato and Portamento](https://www.midimanuals.com/manuals/kurzweil/k2000/owners_manual/k2000ownersmanual.pdf#page=65).
Mono mode sounds one note at a time; Legato Play does not restart
the attack while another key is held; Attack Portamento permits
gliding between detached notes, while its off mode requires overlap.
The documented rate spans 1–3000 keys/second (default 70); at 12 keys/s
a 12-semitone glide takes one second.

The original compact rate was decoded using the envelope-time table.
Replace that with explicit keys/second units and a logarithmic software
index (0–255, 1–3000 keys/s). Index 135 approximates the default 70
keys/s; the original hardware's non-linear discrete value list and
program-file encoding are not reproduced. The default Attack
Portamento flag is on, but is inert unless mono portamento is enabled.
Interrupted overlapping glides start from the actual current pitch,
not the previous target. Detached attacks start from the last triggered
pitch only when Attack Portamento is enabled. The glide is in cents
before keymap and other pitch modulation.

## Host API

```rust
use leviathan_dsp::k2000::{
    mono::MonoProgram, K2000Program, ProgramCommon, encode_portamento_rate,
};
let mut program = K2000Program::default();
program.common.flags = ProgramCommon::FLAG_MONOPHONIC
    | ProgramCommon::FLAG_LEGATO | ProgramCommon::FLAG_PORTAMENTO;
program.common.portamento_rate = encode_portamento_rate(12.0);
let mut mono = MonoProgram::new(program, 48_000.0).unwrap();
mono.note_on(60, 100).unwrap();
mono.note_on(67, 105).unwrap();
let _frame = mono.render_frame(None, None, None);
mono.note_off(67, 64).unwrap(); // fall back to 60, still held
mono.note_off(60, 64).unwrap(); // release
```

Last-held-key priority is a deterministic implementation of the
documented most-recent-note behavior; release of a nonselected key
does not affect the voice, and release of the selected key restores
the newest remaining held key with its original velocity. Repeated
same-key presses collapse to one logical MIDI1 key; velocity-zero
note-on is note-off. Fixed arrays bound storage at 128 keys and
no render-path allocation occurs. Panic clears key and oscillator state.

A continuing, eligible layer retains envelope, sample position and
modulator state on legato. A newly eligible layer starts its attack;
a zone that ceases to match is cut by the existing layer engine.
Detached attacks restart even when a prior release still sounds.
The program is fixed for the lifetime of the host; no live program
replacement is exposed. The same ChannelGlobals runtime from #112
advances in silence and is shared across mono layers without
retriggering. Pedal controller transitions are latched before render,
but exact sostenuto/sustain behavior across mono key fallback and
zone changes still needs reference testing.

## Verification and remaining limits

Tests cover key ordering, fallback, nonselected release, remembered
velocity, zero velocity, overlapping and detached attack behavior,
legato-off retrigger, physical rate units, interrupted glides, and
shared free-running globals. No Rust tests were run locally; require
workspace, no_std and Android CI. The parent branch must pass and
merge first.

MonoProgram currently hosts at most three mono layers independently
of LayerPool<24>; the polyphonic pool still rejects mono programs.
A future multichannel allocator must account for mono and poly layers
under the same hardware budget. True stereo layers, sample-root changes
and hardware multisample portamento transitions, release-triggered
layers, exact hardware rate list, control timing and actual DSP
responses remain outstanding. This is not hardware parity and is
not a claim of complete COMMON behavior. No K2600-specific behavior
is included.
