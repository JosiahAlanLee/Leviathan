# Kinetic Sculpture

Open [kinetic-sculpture.leviathan.json](../examples/kinetic-sculpture.leviathan.json)
and press Play. The tracker lanes are silent. The pattern's Feedback automation
is patched to Drive, so the blades receive harder kicks in the middle of the loop.

![Eight tiers of blue and turquoise blades with brass weights](media/kinetic-sculpture.png)

## First performance

1. In a new project choose **Patch Studio → Starter Patches → Kinetic Sculpture**.
   The starter sends Mix to Master Aux and runs in Composition mode. In an existing
   patch use **+ ByteBusLab → Kinetic Sculpture** and connect Mix yourself.
   Each patch can host one sculpture.
2. Select a **Mesh** pass in the visual graph and choose **Kinetic Sculpture**.
   Try tilt 26°, scale 79% and orbit 0 for a stationary camera. The sculpture
   plays with or without the visual pass.
3. Start with **Drive** at 0.65. Lower **Threshold** to catch softer crossings.
   Raise it for rests. Sweep **Coupling** to change which blades play.
4. For a breakdown, turn Drive down to zero and let the springs settle. Raise
   **Damping** for a quicker stop. Disconnect any positive Drive CV first.
5. For a repeatable entrance, pulse **Reset** on a downbeat. With an external
   clock, reset clears the sound and motion and the next rising clock edge starts
   the figure. A simultaneous rising clock edge starts it immediately.
   A reset repeats the figure when the following controls and timing repeat.

## Play from a patch

| Input | Action |
| --- | --- |
| Clock | A cable replaces Ticks / beat. Every rising edge kicks one blade. |
| Reset | A rising edge clears the field, ringing voices and pickup. |
| Drive | Adds 0.1 per volt to kick strength. |
| Coupling | Adds 0.1 per volt to spring coupling and strike feedback. |
| Damping | Adds 0.1 per volt to energy loss. |
| Transpose | Adds 1 octave per volt after pitch selection. |

The three motion controls clamp to 0–1. These are Patch Studio signal levels.
For a first modular experiment, route a slow changing voltage to Drive and a
regular pulse to Clock. Leave Damping low enough for motion to survive between
pulses. A burst can stir the sculpture even when some notes are suppressed.

**Mix** is a four-voice stereo bell instrument. Set Mix gain to zero to keep
sequencing another voice through Pitch (V/oct relative to middle C), Gate
(22 ms) and Velocity (0–10 V). Blade publishes a clocked ByteBus address
on every accepted strike. The top three bits select the ring, the bottom
five select the position around it.

## How the sculpture plays

A driver walks all 256 addresses in steps of 67, alternating direction of force.
Each blade swings on a hinge with spring links around its ring and to adjacent
rings. The simulation runs at 120 Hz on the audio clock. It uses a single angle
per hinge with travel limits. Blades can visually overlap.

The first kick can play immediately. After that the pickup remembers the
fastest blade to cross its resting angle between clocks. At the next tick,
a crossing above Threshold plays a note and nudges the next ring. Each tick
clears the candidate. A 40 ms minimum between strikes limits output to 25
notes per second. Extra kicks still move the field.

Ring and position select a minor pentatonic degree above Root MIDI.
Speed shapes attack and brightness. The four most recent strikes light up
as their tones decay. Live graphics and movie export read the same packed
blade angles and lights. Camera movement never changes the music.

## Render the example

```sh
cargo run -p leviathan-app -- --render-av examples/kinetic-sculpture.leviathan.json kinetic.mp4 --chain --tail 0 --end-fade 1 --rate 48000
```
