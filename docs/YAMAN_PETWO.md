# Yaman / Petwo · 133.3 BPM

Run from the repository root with Rust, Python 3.11+ and FFmpeg (including libmp3lame and ebur128) on PATH. Use a fresh output directory. The reference environment used Python 3.12.

```sh
python -m pip install numpy==2.3.5 scipy==1.17.0 mido==1.3.3
python tools/yaman_petwo/render.py out/yaman-petwo
```

This offline example generates a 48 kHz stereo 24-bit FLAC, 320 kbps MP3, MIDI file and Strokes.csv. Intermediate audio lives in a temporary subdirectory. Allow about 2 GB of available RAM. The Python dependencies only apply to this example.

## Signal path

The [Sigil Reader](SIGIL.md) drives Namagiri through Dream feedback. The Rust example checks its pitch stream against a separate walk over the name bytes. Four-note source groups select Yaman-inspired cells, with a lower Ni–Re–Ga gesture and raised fourth over A. The undoubled Jupiter Kamea banks use Yarrow seed 42. The source contour before remapping sets the VCA accents. Only the effects returns get bandpass filtering on the melodic bus.

| Bars | Voices |
| --- | --- |
| 1–8, 9–16 | CZNS, then XCZ |
| 17–48 | Both, with XCZ one sixteenth behind |
| 49–56, 57–64 | TOTT, then ATO |
| 65–96 | Both, with ATO one sixteenth behind |

After the initial four generations of each voice, the duets resume at generations 4/4 and 49/129. To change the cells or selection rules, edit crates/leviathan-dsp/examples/yaman_petwo.rs. The mixer checks the source cycle lengths and pitch classes. Adjust those checks if changing the underlying sequence or mode.

The first two percussion parts adapt the 16-pulse figures in [Petro 2](https://zorinco.com/djembe/rhy/rhythms/pdf/petro2.pdf). This is an electronic arrangement with synthesized strikes, additional support patterns and seeded microtiming. Edit the six rows in tools/yaman_petwo/drum.py. Uppercase accents a hit and a dash rests.

MIDI uses 960 PPQ, a rounded 450113 µs quarter note, channels 1/3/5/7 with ±6 semitone bend range, and six drum tracks on channel 10. MIDI approximates the glides and drum articulations. Strokes.csv carries the individual strike classes and sample positions. Audio uses the exact rational tempo 1333/10.
