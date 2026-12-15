# Double Helix

Open [double-helix.leviathan.json](../examples/double-helix.leviathan.json) and press Play.
All tracker notes are off. The patch generates the music, and the pattern's Feedback
automation rotates the plates through the pickup. Disconnect that cable to hear the
same scan with fixed rotation.

![Turquoise and vermilion plates crossing at the pickup](media/double-helix.png)

## Play it

1. In a fresh project, choose **Patch Studio → Starter Patches → Double Helix**.
   The starter connects Mix to Master Aux and follows transport in Composition mode.
   To add the node to an existing patch, use **+ ByteBusLab → Double Helix**
   and connect Mix yourself.
2. Choose a **Mesh** pass in the visual graph and select **Double Helix**.
   It follows the first unbypassed Double Helix node in patch order. With no active
   node the mesh shows the default shape. Camera orbit only changes your viewpoint.
3. Start with **Stride 16** for a repeating 16-position figure. Change it to **11**
   to visit all 256 positions before the cursor wraps. **Ticks / beat** controls
   the internal clock. The cursor can repeat while the notes keep changing.
4. Lower **Reach** below halfway for rests. Above halfway, both strands can sound
   together. Turn **Rotation** slowly to trade notes between them. Raise **Coupling**
   to let each strike pull subsequent plates into or out of range.
5. Set **Mix gain** to zero to use just the control outputs. Patch Pitch A and Gate A
   to a voice and Width A to a timbre input. Repeat with B for a second voice.

## What makes a note

Each tick samples the pair at the cursor. The strands are half a turn apart.
The component facing the pickup determines whether a plate plays. The perpendicular
component picks a degree across two Dorian octaves above **Root MIDI**. B starts
a fifth higher. Width sets strike strength and upper partials. Radial length sets
decay. The stereo monitor pans the strands apart.

Each strand remembers its latest strike. A damped traveling wave offsets the angle
of nearby plates, with distance measured around the 256-step loop. The audio engine
evaluates just the current pair. The GPU draws all 512 boxes from the same clock,
geometry and strike history. This approximation has one wave per strand and no
plate-to-plate collision solver. Rendering speed cannot advance the sequencer.

## Patch signals

| Input | Behavior |
| --- | --- |
| Clock | A connected gate replaces the internal clock. Each rising edge advances one step. |
| Reset | A rising edge clears ringing and returns the next strike to position zero. |
| Winding | Adds one turn per volt, limited to 1–12 turns. |
| Rotation | Adds one turn per 10 V. |
| Reach | Adds 0.1 per volt, limited to 0–1. |
| Transpose | Adds 1 octave per volt after quantization. |

Pitch A/B hold the last pitch in V/oct relative to middle C. Width A/B hold
0–10 V. Gate A/B last up to 25 ms, shortened by the next tick. Cursor sends a
clocked ByteBus word from 0 to 255. Tick pulses even when both plates miss.

## Render the example

```sh
cargo run -p leviathan-app -- --render-av examples/double-helix.leviathan.json double-helix.mp4 --chain --tail 0 --end-fade 1 --rate 48000
```
