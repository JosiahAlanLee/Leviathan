# Ion virtual analog

`crates/leviathan-dsp/src/ion.rs` is a clean-room virtual-analog engine modelled
on the Alesis Ion / Micron / Akai Miniak family, written from public manuals and
public SysEx documentation. Hardware parity has not been established; no factory
ROM data is included. It has three oscillators with sync and 3-op FM, 20 filter
types (including combs and vocal formants), drive stages, three ADSSR envelopes,
two LFOs, sample-and-hold, a 12-slot mod matrix, a tracking generator, two effects
slots and a single-program SysEx parser (`IonSynth::load_program_sysex`).

## As a tracker machine

`ion` (id 35, badge `ION`) plays one Ion lane machine (two voices) per lane, folded
from that lane's program: the init program unless it was edited in the Ion panel.
Its eight knobs bend the lane's program; at their defaults it plays unchanged.

| Knob | Default | Effect |
| --- | --- | --- |
| Decay | 0.5 | amp decay and release, 1/16 to 16 times the program's |
| Cutoff | 0.5 | filter 1 cutoff, five octaves either way of the program's |
| Resonance | 0.35 | filter 1 resonance, 0 through the program's to 0.97 |
| Filter | 0.0 | filter 1 type: the program's at 0, then the 20 types in order from MG 4-pole low-pass |
| Shape | 0.5 | oscillator 1 and 2 shape, -1 through the program's to +1 |
| FM | 0.0 | FM amount from the program's to 1 (linear 2→1 if the program has no FM) |
| Drive | 0.2 | drive level, 0 through the program's to 1 |
| Filt Env | 0.5 | filter 1 envelope amount, -1 through the program's to +1 |

The lane machines (about 10 KB each) live in host storage passed through
`CaptureSamples::ion`, outside `SynthRack`'s 360 KiB budget, as the CZ Tone Mix
state does. Live playback and WAV/stem export provide it; a render without it is
silent on Ion lanes. Heavy export refuses the Ion. A lane that switches away from
the Ion mid-note cuts its release tail.

## The Ion panel

An Ion lane's inspector has an **Ion panel…** button. It opens the 30-knob panel
(`ion_panel.rs`) in a window, on that lane's program; parts A–H are lanes 1–8.
Edits play at once and are saved with the project, under `instruments.ion`, as
each program's fields in order (`ion_lane::program_words`). A project with a
number out of range in a saved program fails to load. **LOAD .SYX** reads a
single-program Ion/Micron dump from a path into the lane. **MICRON PULL**, which
would ask hardware for its edit buffer, is not wired up yet. The pitch and mod
wheels (PTCH, M1, M2) play the lane live and are saved with the project too, so an
export hears them where they were left; the pitch wheel springs back to centre
unless LATCH PB is on.

The lane machine plays the program's oscillators, filters, drive, envelopes,
LFOs and mod matrix. The program's two effects slots belong to the eight-part
`IonSynth`, which nothing in a song plays yet, so effects edits are saved but not
heard.

## In Patch Studio

The Ion's filter, oscillator bank, drive, envelope and LFO are also patch
modules; see [Modular Patch Studio](MODULAR_PATCH_STUDIO.md#ion-modules).
