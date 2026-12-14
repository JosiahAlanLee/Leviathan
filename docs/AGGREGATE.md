# Aggregate synthesis

Open [Eight switches](../examples/aggregate-demo.leviathan.json) and press Play. The same Chord Stab phrase plays twice. Each four-row group sets a new ByteBus word. Listen for the low notes acquiring moving overtones and the attacks leaving a metallic tail.

To process a different song, choose **Aggregate · transform lane 1** from the Patch Studio presets. This replaces the current graph and uses a Replace return on lane 1. For an existing patch, add **Aggregate · 32-band resynthesis** and cable it manually.

## Play the spectrum

- **Analyze L/R** supplies the levels for 32 quarter-octave bands from 55 Hz to about 11.84 kHz. The strip shows the louder side of each band. The audio uses both envelopes independently. Attack is about 2 ms. Release ranges from 2 ms to 2 seconds.
- Pick a sound, then click cells in map A or B. Each row covers one octave, low to high. Hover for center frequency. Fill applies the selected sound to a whole map. Mixed B restores the factory blend. The A → B button copies A into B.
- **Morph CV** adds volts divided by ten to the A → B slider. A set **Octaves** bit forces its four bands to B regardless of morph. Bit 0 covers the bottom octave. A clear bit follows the slider and CV. Changes slew with a 4 ms time constant.
- **Hold** at 1 V or above captures the current envelopes and stops writing to the grain buffer. Engage it during a sound. Bells continue to decay. A tracker Trigger strikes them again from those levels. Carrier still needs live material.
- **Harmonic** moves synthesis frequencies from the analysis centers toward integer multiples 1 through 32 of Root Hz. **Pitch** transposes the result by up to four octaves either way at 1 V/oct. The analysis frequencies stay put.
- **Peak CV** gives the largest envelope across both channels × 10, capped at 10 V. Try routing that to another node's filter cutoff.

| Cell | Sound |
| --- | --- |
| S | Sine at the synthesis frequency |
| W | Walk varies the second harmonic with a seeded random walk each period |
| B | Bell rings at the fundamental and 2.71 times that frequency on rising energy |
| Br | Breath filters noise around the synthesis frequency |
| G | Grain repeats a tapered packet from 1,024 frames of stereo history each period |
| C | Carrier filters live audio around the synthesis frequency |
| – | Mute removes this band from the map |

Patch another lane into **Material L/R** to supply Grain and Carrier. With that input open, both use Analyze. Try a drum loop driving the envelopes of sustained strings, then assign the bottom octave to Sine to keep a pitched foundation.

## Limits and signal path

This is an original streaming filter bank. A sliding partial can excite several fixed bands. Wet audio replaces the original phase. Left and right share oscillator phases and noise but have independent analysis levels, material samples and filter states. No pan or widening is applied. A mono input with mono material stays centered. Wet gain precedes a ±2 wet bound. Wet at zero passes finite input unchanged.

The analysis skips centers at or above 45% of the sample rate. Synthesis fundamentals fade from 40% to 45%. Grain and modulated sounds can still produce broadband energy. Two banks are reserved per patch, including bypassed nodes. Processing uses fixed storage and no FFT block or lookahead. Reset, bypass transitions and sample-rate changes clear history. Saved projects store the two maps and controls, excluding live audio and held levels.

Named controls under `aggregate.` are `morph`, `root_hz`, `harmonic`, `release_ms`, `ring_ms`, `mix`, `gain` (wet) and `output_gain` (whole node). The module uses existing Patch Studio commands and shortcuts.
