# Mix buses and FX returns

Open **Mixer → Mix buses & FX returns** and enable the mixer. With the switch off, the original signal path and stem layout are preserved. Disabling keeps the settings for later. Use a build with bus support when sharing these projects.

## Pressure Mix starting point

Assign lanes 3 and 4 to A (kick and sub), 7 and 8 to B (Ion and ESQ-1), 1 and 2 to C (Coda), and 5 and 6 to D (percussion). Try a small Delay send on B and an FX send on C. Solo Echo / BEND to set the wet level. Turn off solo to hear the full mix. These are starting routes. The external convolution, resonators and additional noise layers in the listening master are separate.

## Signal path

- Each lane feeds one destination after its inserts, dynamics, fader, audible mask and pan. Direct keeps the existing lane sends. A grouped lane retains its lane send settings for later but uses only the group sends. This includes send automation and locks.
- Group inserts run high-pass, compressor, Drive and stereo width in that order. The compressor can listen to itself or a lane after its EQ, including a muted lane. Balance attenuates the opposite channel. Centre preserves stereo gain.
- Delay and FX sends follow the group fader. The global delay send sets the minimum just as it does on direct lanes. FX feeds the existing Echo / BEND path. Both shared returns have their own inserts, balance, levels and meters. Neither return can feed itself.
- Mute wins over solo. Group solo isolates the selected groups and excludes Direct and Patch AUX. Return solo keeps the effects fed and removes dry audio and AUX. Solo both a group and a return to isolate that group's send. Tails already in shared effects continue after source mute. Return mute silences the tail without clearing it.
- Routing and solo selection are live switches. Set routes before playback for clean transitions. Fader gain ramps at one unit per 5 ms. Meters show stereo sample peaks after the strip.

## Export

Choose **Include stems** and select **Stem** on each group to print. The CLI uses the same saved choices with `--stems`. All stems follow the export fade. In bus mode the version 2 manifest identifies Direct, the selected post-insert groups, the actual shared delay, FX and Patch AUX. Sum those once. Leave out the individual lane files, which are alternate dry sources before group processing. Missing groups are recorded as null. The master also applies its own EQ, Drive, DC filter and limiter. Offline project mastering still applies only to ordinary stereo exports.

Heavy score export does not support enabled mix buses. Use native playback or WAV export.
