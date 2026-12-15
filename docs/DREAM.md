# Namagiri Dream

Patch a pitch and clock. DREAM holds the latest note in volts per octave and PLAY goes high for the answer. In Auto, 16 rising edges record a phrase and the next 16 play the answer, ignoring new pitch input. The 33rd edge begins fresh capture. Pitch rounds to the nearest semitone within ±5 V. Clock only the steps you want to learn. A held pitch on a rest counts as a repeated note if clocked.

For manual use turn Auto off. Capture up to 16 notes in a rolling window. Pulse SLEEP to freeze capture and hold the output. One answer note is computed per sample until ready. RECALL arms playback from the start on the next clock (including a simultaneous edge). It also works without waiting for sleep, computing missing notes on demand. Manual playback loops. FORGET takes priority, clears memory and returns to listening. State is transient. Patches retain the mode and cables.

## Rule

Keep the source pitch vocabulary. Starting at its last note, aim for the inverse of each successive source interval. Skip unisons where possible. Prefer a directed pair absent from the entire input, including its wrap. Within that class minimize semitone distance to the target, adding four for each prior visit to that candidate in the answer or sixteen if the approach was also identical. Break ties by first occurrence. A constant phrase stays constant. Two pitches can force familiar transitions.

For example, 0, 3, 5, 7 semitones above C becomes 3, 0, 5, 3. This is deterministic constrained composition. No model training or background thread is involved.

## Patch Studio

Choose **Namagiri Dream → Kamea**. Transport clocks both Namagiri and Dream. Yarrow controls Kamea's banks. Dream supplies its pitch. Transport reset clears Dream.

Run the isolated melodic example from the repository root with

    cargo run --release -p leviathan-dsp --example dream > dream.f32 2> notes.log

The output is stereo 48 kHz little-endian float32. At 106⅔ BPM each 4.5-second call precedes its 4.5-second answer. The first two pairs are dry. The last 16 lines on stderr give the MIDI pitches.
