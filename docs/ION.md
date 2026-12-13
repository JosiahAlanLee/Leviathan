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
from the Ion's init program. Its eight knobs bend that program; at their defaults
it is the init program.

| Knob | Default | Effect |
| --- | --- | --- |
| Decay | 0.5 | amp decay and release, 1/16 to 16 times the init times |
| Cutoff | 0.5 | filter 1 cutoff, five octaves either way of 950 Hz |
| Resonance | 0.35 | filter 1 resonance, 0 to 0.97 |
| Filter | 0.0 | filter 1 type, the 20 types in order from MG 4-pole low-pass |
| Shape | 0.5 | oscillator 1 and 2 shape, -1 to +1 |
| FM | 0.0 | linear FM from oscillator 2 to 1 |
| Drive | 0.2 | drive level |
| Filt Env | 0.5 | filter 1 envelope amount, -1 to +1 |

The lane machines (about 10 KB each) live in host storage passed through
`CaptureSamples::ion`, outside `SynthRack`'s 360 KiB budget, as the CZ Tone Mix
state does. Live playback and WAV/stem export provide it; a render without it is
silent on Ion lanes. Heavy export refuses the Ion. A lane that switches away from
the Ion mid-note cuts its release tail.

Not included yet: the 30-knob panel, saving edited programs with the project,
and the eight-part `IonSynth` with its effects in a song.
