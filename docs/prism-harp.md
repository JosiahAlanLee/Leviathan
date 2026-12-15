# Prism Harp

Open [Prism Harp](../examples/prism-harp.leviathan.json), start audio, press Play and open **Visuals**. The lower harp starts alone. A second lane answers an octave higher. Both play the same seven colors. The project embeds the Scene shader and needs no samples.

![Prism Harp playing the example in Leviathan](media/prism-harp.png)

## Play by hand

1. Select an instrument lane and open **Lane Patch**. Search for **Prism Harp** or **HARP**. You can also use a Step Lock to borrow the harp for a single note.
2. Pause playback, then tap or drag across the colored strip. Position along the string changes the sound. Try the center and then the upper edge. The strip auditions notes without writing to the pattern.
3. Click **Load harp shader** to replace the current Scene shader, or choose **Visuals → Prism Harp**. Save a copy of a custom shader first if you want to keep it. If a multipass graph is active, route Scene to the displayed output.
4. Use **Free running** for live MIDI and paused audition. **Composition** holds the projected image while paused and advances on the audio clock during playback. The lane strip still meters live plucks. The full shader needs wgpu.

With **Pluck** around 0.28 and **Bridge** up, strike red D and watch blue A. D's third harmonic coincides with A's second harmonic. Set Bridge to zero, let the strings decay, then repeat to hear the difference. Center plucks suppress even modes.

## Notes and gates

The strings use just intonation. White keys select strings in every octave. A black key selects the preceding white key. Use **Octave** to move the instrument's register. An ascending run from MIDI 50 through 60 in the middle register gives the following pitches.

| Color | Note | MIDI | Hz | Ratio to D |
| --- | --- | ---: | ---: | ---: |
| Red | D3 | 50 | 146.83 | 1 |
| Orange | E3 | 52 | 165.19 | 9/8 |
| Yellow | F3 | 53 | 176.20 | 6/5 |
| Green | G3 | 55 | 195.78 | 4/3 |
| Blue | A3 | 57 | 220.25 | 3/2 |
| Indigo | B3 | 59 | 244.72 | 5/3 |
| Violet | C4 | 60 | 264.30 | 9/5 |

Play the selected lane from MIDI, enter tracker steps, or route a pitch offset and gate to the instrument lane in Patch Studio. Gate rises and retriggers pluck the selected string. A patched gate with no positive tracker velocity uses full velocity. A held gate sustains the natural decay. For adjacent tracker attacks enable **Use note gates**. One lane keeps previous strings ringing across new plucks. Use multiple lanes for simultaneous attacks. A change to a different machine clears the harp on that lane.

## Shape the sound

| Lane parameter | Effect |
| --- | --- |
| Pluck | Choose a point between 6.5% and 93.5% of the string length. |
| Decay | Set the fundamental's decay time. Higher strings fade faster. |
| Bright | Let upper partials ring longer as you turn this up. |
| Bridge | Excite matching partials on the other strings at each attack. |
| Stiff | Stretch upper partials away from exact harmonic frequencies. |
| Octave | Select the low, middle or high register in equal thirds of the control range. |
| Damper | Shorten the last plucked string's decay on gate release. Zero allows free ringing. |
| Level | Adjust gain before the lane mixer. |

The model sums eight damped modes per string. Bridge transfers energy at the pluck using the ideal harmonic ratios. It approximates sympathetic vibration without simulating a complete soundboard. The display slows oscillation by a factor of 80 while following the actual decay time.

## Use string energy elsewhere

In **Visual Patch Studio**, select a Mesh bus. Set a modulation destination such as **Twist** or **TextureMix**, choose **Harp D · red** as its source and try 60% depth. Apply the graph. Mute the harp lane to remove its contribution. These signals work independently of the Scene shader and the master audio analysis switch.

For custom WGSL, append `prism: array<vec4<f32>, 7>,` after the existing 32-byte prefix of the audio uniform at group 1, binding 1. See the [built-in shader](../crates/leviathan-app/src/gpu_view/prism.wgsl). Each vector carries normalized strength in x and three signed display harmonics in yzw. The strongest unmuted lane for each color supplies that string's state before mixing and effects.

Use native WAV, stem or movie export. Heavy/hvcc does not implement this machine. To render the example from a desktop build with FFmpeg and wgpu, run the following from the repository root.

```sh
./target/release/leviathan-app --render-av examples/prism-harp.leviathan.json harp.mp4 --chain --rate 48000 --tail 2 --end-fade 1
```
