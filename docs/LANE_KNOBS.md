# Lane knobs on the native engines

Native OPM/OPZ FM4 and the extended sampler voice (a loaded sample pack, or a
Trim/Slices sampler window) read all eight of their machine's knobs. Each knob
bends the engine around the sound it already makes, so a knob at its default
leaves that sound exactly as it was. A lane uses its own knob values when the
lane is that machine; a step that switches the lane to another machine uses only
the knobs it locks, with the rest at that machine's defaults.

## FM4 (native OPM and OPZ)

| Knob | Default | Below the default | Above the default |
| --- | --- | --- | --- |
| Decay | 0.35 | carrier D1R/D2R/RR faster, shorter notes | slower, longer notes |
| FmIndex | 0.35 | modulator TL toward 127 (pure sine at 0) | modulator TL toward 10, brighter |
| Cutoff | 0.50 | low-pass, 20 kHz down to 60 Hz | high-pass, 20 Hz up to 1.2 kHz |
| Alg(0-3) | 0.28 | algorithm toward 0 (serial) | algorithm toward 7 (all carriers) |
| C:M Ratio | 0.45 | modulator MUL toward 0 (x0.5) | modulator MUL toward 15 |
| ModDecay | 0.28 | modulator envelope rates faster | slower |
| Op4 Fbk | 0.20 | feedback toward 0 | feedback toward 7 |
| Detune | 0.50 | DT1 spread across O1..O3, one way | the other way |

Modulators and carriers follow the algorithm the Alg knob selects. Cutoff is a
filter after the chip; the chip itself has none. Heavy export still refuses
native FM4.

## Extended sampler

| Knob | Default | Effect |
| --- | --- | --- |
| Decay | 0.35 | below: the sample fades, from 20 ms at 0 to about 5 s; at or above: plays in full |
| ChipClk | 0.42 | below: converter hold from 48 kHz down to 4 kHz; at or above: clean |
| WaveBank | 0.50 | which sample plays (unchanged) |
| LpStart | 0.00 | where playback starts, up to 80% in (Trim/Slices: the window, unchanged) |
| LpWindow | 0.85 | below: plays only part of the rest; at or above: to the end (Trim/Slices: unchanged) |
| LpScan | 0.15 | above: wobbles the read position, up to 8 ms at 6 Hz |
| Mode/Bit | 0.55 | below 0.33 one-shot; to 0.66 as the sample's region says; then a forward loop, and from 0.83 ping-pong, while the gate is held |

Cutoff is the voice's existing filter. Heavy export refuses steps that move
Decay, ChipClk, LpScan or Mode/Bit off their neutral range, or LpStart/LpWindow
without a sampler window.
