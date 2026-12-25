# Shield

A geomantic chart as a sequencer that checks its own sums. Sixteen gates go in. Four bars of rhythm, pitch and ByteBus words come out, and the last figure tells you whether anything went wrong on the way.

Open [Shield](../examples/shield.leviathan.json) and play the chain, or choose **Patch Studio → Starter Patches → Shield · lane 1 casts the chart**. To add one to your own patch, use **+ ByteBusLab → Shield (geomancy)**.

![A chart spoiled by one wrong line, with mould running down to a broken judge](media/shield.png)

## Play it

1. In a fresh project choose the starter patch. It loads the Shield scene too.
2. Put some notes on the first 16 steps of **lane 1**. Leave gaps between them. Each note is a single point and each rest is a double.
3. Play. Shield listens for 16 steps, then reads the chart for 64.
4. Hold a note on **lane 2** for a few steps. One line flips, mould spreads to everything made from it, and the judge jumps up.

Shield listens all the time. The last 16 steps of a reading become the next chart, so a 64-step pattern with notes in its first bar casts the same chart on every pass.

## The chart

Each figure has four lines, and each line is one point or two.

| Bar | Figures | Made from |
| --- | --- | --- |
| 1 | Four mothers | Your 16 steps, four at a time |
| 2 | Four daughters | The mothers read sideways: every top line, then every second line, and so on |
| 3 | Four nieces | Neighbouring pairs, added |
| 4 | Two witnesses, the judge, the reconciler | Pairs again. The reconciler is the judge plus the first mother |

Adding is per line: equal lines give two points, unequal lines give one. That is XOR. Every line of the mothers reaches the judge twice, so a true judge always has an even number of points, and only eight of the sixteen figures can be one. Geomancers used an odd judge as a sign to [add up again](https://www.princeton.edu/~ezb/geomancy/geostep).

## Hearing it

- A figure lasts four steps, one line a step. **A single line taps once. A double line taps twice.**
- Pitch comes from the figure. Three of its lines choose one of eight tones, 0 2 3 5 7 8 9 10 semitones above Root. Its parity chooses the octave: even figures are low and odd ones high.
- So a true judge is always low. When a line is wrong, the judge is high.

The rhythm, the tones and the four-bar reading are musical choices, not tradition.

## Controls

| Control | Effect |
| --- | --- |
| Root MIDI | Pitch of the lowest figure, 24–72 |
| The chart | Click a line below the mothers to choose what Flaw flips. Any one of the 44 makes the judge odd. A mother cannot be wrong: changing one gives a different, true chart. |
| Show the Shield scene | Replaces the Scene shader with the chart in sand |

## Jacks

| Input | |
| --- | --- |
| Mothers 1-2, Mothers 3-4 | ByteBus words that replace the first and last eight points. Bit 0 is the first step. With both patched, reading starts at once |
| Point | A gate that rises during a step makes that step a single |
| Clock | One step per rise. Unpatched, uses the clock of Mothers 1-2 |
| Cast | Starts a new chart on the next clock, from the latest points |
| Flaw | While high, flips the chosen line and everything made from it |
| Reset | Forgets everything. A clock that rises with it is step 1 |

| Output | |
| --- | --- |
| Taps | The rhythm, in gates of up to 20 ms |
| V/Oct | The figure being read. 0 V is C4 |
| Root V/Oct | The last true judge. It holds through a flaw, so other voices can follow it |
| Figure | The figure in the low four bits and its place, 0–15, in the high four. Clocked every step |
| Judge | The judge, clocked at Start |
| Botch | High while the judge is odd |
| Start | One sample at the first step of a reading |

Point waits for a rise anywhere in the step because the transport clock does not swing and notes do. Tied notes therefore count as one point, and a note nudged early falls into the step before. The taps follow the clock, so they do not swing.

## Picture

**Visuals → Shield** draws the first Shield in the patch that isn't bypassed. Pits open as the reading reaches them, and the line being read glows with an antlion in it. Blue marks the lines being added. Roots carry each sum down. The ring round the judge is whole only when the judge is even. Without a Shield in the patch you see bare sand.

It has been checked on a software renderer, not timed on a graphics card.

For custom WGSL, append `shield: vec4<u32>` after `prism` in the audio uniform at group 1, binding 1. See the [built-in shader](../crates/leviathan-app/src/gpu_view/shield.wgsl).

| Word | Value |
| --- | --- |
| x | Points being read in the low 16 bits, points heard in the high 16 |
| y | Step 0–63, or 64 while listening. The count heard sits above bit 8 |
| z | The flawed line, 0–43, or 99 for none |
| w | How far into the step, as `f32` bits |

## Figures

`⚖` can be a judge. The value reads the lines from the top: 1, 2, 4, 8 for a single point.

| | | | |
| --- | --- | --- | --- |
| 0 Populus ⚖ | 4 Albus | 8 Tristitia | 12 Fortuna Major ⚖ |
| 1 Laetitia | 5 Amissio ⚖ | 9 Carcer ⚖ | 13 Puella |
| 2 Rubeus | 6 Conjunctio ⚖ | 10 Acquisitio ⚖ | 14 Caput Draconis |
| 3 Fortuna Minor ⚖ | 7 Cauda Draconis | 11 Puer | 15 Via ⚖ |

## Render the example

```sh
cargo run --release -p leviathan-app -- --render-av examples/shield.leviathan.json shield.mp4 --chain --tail 1 --end-fade 1
```
