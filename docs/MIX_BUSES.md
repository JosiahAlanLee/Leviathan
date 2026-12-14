# Mix buses and FX returns

Open **Mixer → Mix buses & FX returns** and enable the mixer. With the switch off, the original signal path and stem layout are preserved. Disabling keeps the settings for later. Use a build with bus support when sharing these projects.

## Pressure Mix starting point

Assign lanes 3 and 4 to A (kick and sub), 7 and 8 to B (Ion and ESQ-1), 1 and 2 to C (Coda), and 5 and 6 to D (percussion). Try a small Delay send on B and an FX send on C. Solo Echo / BEND to set the wet level. Turn off solo to hear the full mix. These are starting routes. The external convolution, resonators and additional noise layers in the listening master are separate.

## Automation

Enable the mixer and route the lanes first. In the tracker, select a C1–C8 column and choose the strip by name. In the floating Controls editor or Morph picker choose **Buses / returns**. Set, Ramp, LFO, Return and [linked phrases](control-lanes.md#reusable-automation-phrases) use the regular control clock. Add individual bus targets in Morph to blend their effective values between snapshots.

| Strip | Level (0–2) | Balance (−1 to +1) | Delay send (0–1) | FX send (0–1) |
| --- | --- | --- | --- | --- |
| Group A | 0x8A0 | 0x8A1 | 0x8A2 | 0x8A3 |
| Group B | 0x8A4 | 0x8A5 | 0x8A6 | 0x8A7 |
| Group C | 0x8A8 | 0x8A9 | 0x8AA | 0x8AB |
| Group D | 0x8AC | 0x8AD | 0x8AE | 0x8AF |
| Delay return | 0x8B0 | 0x8B1 | — | — |
| Echo / BEND return | 0x8B2 | 0x8B3 | — | — |

The CLI catalog lists these under `mix_buses`. They use the existing Master target in project files. For example, `{"master":{"parameter":2216}}` selects Group C level. The mixer displays the authored base. A Return cell removes the score override and picks up the current base, even after a live fader edit. Morph applies after the score. Mute and solo still gate the resulting signal. Disabling the mixer bypasses the bus controls while the score continues. Routing, mute, solo and print selection stay manual.

### Exchange Mix exercise

With Coda on C and percussion on D, try a two-bar pickup at normal speed. Set C1 to Group C level and C2 to Group D level. On row 00 set them to 0.38 and 1.0. On row 10 (hex) ramp them to 0.95 and 1.56 over four beats. This compresses the breakdown and re-entry into eight beats. For a delay throw, use C3 to raise Group C delay send on the last call and ramp it back to zero. Leave the delay return up so the tail rings out. The global delay send still sets the floor. Use a short Ramp for smooth send changes.

## Signal path

- Each lane feeds one destination after its inserts, dynamics, fader, audible mask and pan. Direct keeps the existing lane sends. A grouped lane retains its lane send settings for later but uses only the group sends. This includes send automation and locks.
- Group inserts run high-pass, compressor, Drive and stereo width in that order. The compressor can listen to itself or a lane after its EQ, including a muted lane. Balance attenuates the opposite channel. Centre preserves stereo gain.
- Delay and FX sends follow the group fader. The global delay send sets the minimum just as it does on direct lanes. FX feeds the existing Echo / BEND path. Both shared returns have their own inserts, balance, levels and meters. Neither return can feed itself.
- Mute wins over solo. Group solo isolates the selected groups and excludes Direct and Patch AUX. Return solo keeps the effects fed and removes dry audio and AUX. Solo both a group and a return to isolate that group's send. Tails already in shared effects continue after source mute. Return mute silences the tail without clearing it.
- Routing and solo selection are live switches. Set routes before playback for clean transitions. Fader gain ramps at one unit per 5 ms. Meters show stereo sample peaks after the strip.

## Export

Choose **Include stems** and select **Stem** on each group to print. The CLI uses the same saved choices with `--stems`. All stems follow the export fade. In bus mode the version 2 manifest identifies Direct, the selected post-insert groups, the actual shared delay, FX and Patch AUX. Sum those once. Leave out the individual lane files, which are alternate dry sources before group processing. Missing groups are recorded as null. The master also applies its own EQ, Drive, DC filter and limiter. Offline project mastering still applies only to ordinary stereo exports.

Heavy score export does not support enabled mix buses. Use native playback or WAV export.
