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

## Parametric EQ and parallel processing

Enable the bus mixer and expand **Parametric EQ** on a group or return. The editor shows the wet EQ curve at the session sample rate. Enable EQ, then drag a point or edit the frequency, gain and Q below it. The high-pass and low-pass bands offer 12 or 24 dB/octave slopes. The other four bands are low shelf, two peaks and high shelf. **Reset EQ** restores a disabled flat EQ.

**Exchange clicks** replaces the EQ with a starting point for Coda after the resonators. It cuts 522 Hz by 6.5 dB at Q 8 and adds a 1.7 dB high shelf at 1.9 kHz. This approximates the original mix's blended notch and filtered boost. Set **Insert mix** to 1 to hear the full correction.

**Insert mix** blends the strip input with the output of its high-pass, compressor, Drive, width, resonators and EQ. A return's input is the effect output, so Dry on a convolution return still plays the room. The mix is linear and stereo linked. At 0.35 you hear 65% input and 35% processed audio. The processed chain keeps running at zero so its tails and compressor envelope are ready when you bring it back. Rhythmic gain, level, balance, mute, sends and stem taps follow the blend.

- For parallel drums, put percussion on D, set the compressor's own mix to full, compress until the room comes up between hits, then try **Insert mix** at 0.25. Match the level when comparing. Avoid blending twice unless you want that effect.
- For parallel filtering, enable the EQ high-pass and low-pass, narrow the band and use compressor makeup or Drive for extra level in the processed path. A linear blend alone cannot boost a band above unity.
- Active 2× and 4× Drive delay the dry tap by 16 and 24 samples respectively, including at zero insert mix. Crush and 1× use zero delay. This aligns the two branches within a strip. EQ phase shift remains audible when blending.

Choose **Buses / returns → Insert mix** in C1–C8 or Morph. Master IDs are 0x8C8–0x8CB for A–D, 0x8CC for Delay, 0x8CD for Echo / BEND and 0x8CE for Convolution. Full-scale changes slew over 5 ms. EQ bands are saved settings. Old projects load with EQ disabled and insert mix at 1, preserving the existing chain.

## Tuned resonators

Route Coda to Group C, expand **Tuned resonators** on C and choose **Exchange steel**. Listen for a pitched tail after each click. Use **Zero amount** to hear the dry clicks again. To put the ringing only in the room, enable a convolution send and load the preset on the convolution return instead.

Exchange steel uses the eight peaks from *Sounding Line (Exchange Mix)* at 349, 522, 697, 986, 1045, 1399, 2091 and 2787 Hz. **Short brass** gives a tighter harmonic response. **Glass** spreads out the higher frequencies and sustains them longer. Each preset replaces the whole bank and raises Amount.

- Adjust each peak's frequency, nominal 60 dB decay time (20–8000 ms) and level (0–2). Zero level mutes a peak. Frequencies at or above half the sample rate are silent. Transpose moves all eight frequencies in semitones and preserves decay settings.
- Drive and Ceiling saturate the sum of the peaks independently in each channel. Amount (0–2) scales that signal before adding it to the dry strip. Leave headroom for the sum. A change of one unit takes 5 ms. At zero the bank clears its tail and bypasses processing. All strips start bypassed.
- In **Buses / returns**, automate **Group C resonator amount** with C1–C8 or Morph. Try a ramp from 0.31 to 1.36 to bring out a reply. Master IDs run from 0x8C1 through 0x8C4 for A–D, then 0x8C5 for Delay, 0x8C6 for Echo / BEND and 0x8C7 for Convolution. The remaining settings are saved with the strip.

## Rhythmic gain

Open **Mixer → Mix buses & FX returns**, enable the mixer, then expand **Rhythmic gain** on any group or return. The graph shows one cycle of stereo gain at the saved depth. Top is unity and bottom is silence. Every strip starts at zero depth. No detector or sidechain input is needed.

### Exchange Mix setup

Keep the kick on Direct and route the sub to A. Choose **Exchange** on A, **Keys** on B for Ion and ESQ-1, and **Drums** on D for lighter movement. Keep the clicks on C steady. Try **Keys** on the convolution return to pull the room down on each beat while leaving the direct clicks intact. A kick routed to A with the sub would duck too.

All three presets replace the current shape and use a quarter-note cycle. Exchange drops to 7.5% gain on the beat, reaches 8% at 10.5% of the cycle and 55% at 32%, then holds unity from 53% to 91% before falling into the next beat. Keys and Drums apply 64% and 26% of that attenuation. **Zero depth** clears the base attenuation and keeps the timing settings.

| Control | Effect |
| --- | --- |
| Depth | Maximum linear attenuation from 0 to 1. A value of 0.6 leaves 40% gain at the dip. |
| Cycle | Sixteenth notes through eight beats, including dotted and triplet choices. Project field `ticks` uses twelfths of a quarter note. |
| Offset | Delays the dip by a fraction of the cycle. Set 0.5 for the offbeat. |
| Hold | End of the low part of the cycle. |
| Full by | Phase where recovery reaches unity. |
| Lead | Fraction at the end of the cycle spent dropping into the next dip. |
| Bend | Higher values recover more gain early in the rise. |

The score beat sets phase across tempo and pattern changes. The shape keeps cycling through kick dropouts. Stopping transport releases the attenuation, including during export tails. The existing level slew limits rapid moves to one gain unit per 5 ms. The graph shows the target before this smoothing. Group gain follows the inserts and affects the group stem and all post-fader sends. Return gain changes the wet output without clearing the effect history. Direct and Patch AUX stay outside the shaper.

### Automate depth

Choose **Buses / returns → Duck depth** for the desired strip in C1–C8 or Morph. Set depth to zero during a breakdown, then ramp back to 0.925 over the last four beats. A Return cell restores the saved base before morph. The seven Master parameter IDs are 0x8BA–0x8BD for A–D, 0x8BE for Delay, 0x8BF for Echo / BEND and 0x8C0 for Convolution. The other shape settings are saved per strip. Default shapes are omitted from project files.

## Convolution return

1. Enable the bus mixer and route the desired lanes to A–D. For a Sounding Line starting point, put the clicks on C and percussion on D.
2. Under **Convolution return** select **Tube**. Raise C's **IR** send from zero to about 0.10. Try 0.04 on D. Solo Convolution to hear the reflections, then clear solo to judge the dry/wet balance.
3. Use a short ramp on C's convolution send at the end of a call. Turn the send down to let the response decay. Lowering the return instead also turns down the tail.
4. For your own response, paste a local mono or stereo WAV path and choose **Load IR**. Save the project to embed the response. **Clear IR** stops the tail and removes the response. Changing responses resets the convolution history and return inserts, so switch during silence. Failed imports keep the current response.

A single stereo response is shared by all four post-fader sends. Left feeds left and right feeds right. Mono responses use the same filter on both channels. There is no crossfeed or dry compensation. The wet strip includes high-pass, compression, Drive, width, tuned resonators, EQ, insert mix, rhythmic gain, level, balance, mute, solo and meters. Neither the master delay floor nor Echo/BEND feeds this return.

The generated Small (540 ms), Cavern (950 ms), Tube (1.4 s) and Void (2.95 s) responses use independent stereo noise, exponential decay and 9, 22, 28 and 54 ms of leading silence respectively. These are new deterministic variations on the Exchange Mix spaces. The partitioned FIR adds **512 frames** to the wet path, about 10.7 ms at 48 kHz. The dry path keeps its timing.

**Import and recall.** Use a non-silent mono or stereo PCM or float WAV at 8–192 kHz, no longer than 3 seconds or 192,000 source frames, whichever comes first. Longer files are rejected. Import scales both channels together to fit signed PCM16. The project stores the result under `instruments.impulse` using the compact capture format. At playback or export rate the host resamples with a windowed sinc and applies a common energy normalization based on the stronger channel. This preserves relative stereo gain. Absolute IR gain is set by the sends and return. Use a build with convolution support to reopen these projects.

**Automation.** The Buses / returns picker uses Master IDs 0x8B4 for level, 0x8B5 for balance and 0x8B6 through 0x8B9 for A–D convolution sends. The ranges match the other returns and group sends. The saved mixer fields are `ir_sends` and `ir_return`. Defaults keep the original six-strip array intact and all IR sends at zero.

**Export.** With the bus mixer enabled and an impulse loaded, stem bundles include `convolution_return.wav` and a version 3 manifest. Add that stem once to the version 2 sum. The final master EQ, Drive, DC removal and limiter follow the wet/dry sum. Set the export tail to at least the response duration plus 512 frames after the last source sound. Three and a half seconds covers the longest response after the last excitation.

**Performance.** The editor prepares the kernel outside the callback. The worker reserves three seconds of frequency history at startup (about 2.2 MiB at 48 kHz) and the longest prepared kernel uses about the same again. FFT work stops after the tail drains. Higher rates raise both the partition count and the number of blocks per second. Start with 48 kHz for live use, test with the full arrangement and raise the audio buffer or shorten the response if needed. Very high rates with long IRs are best rendered offline.

## Signal path

- Each lane feeds one destination after its inserts, dynamics, fader, audible mask and pan. Direct keeps the existing lane sends. A grouped lane retains its lane send settings for later but uses only the group sends. This includes send automation and locks.
- Group inserts run high-pass, compressor, Drive, stereo width, tuned resonators, EQ, insert mix and rhythmic gain in that order. The compressor can listen to itself or a lane after its EQ, including a muted lane. Balance attenuates the opposite channel. Centre preserves stereo gain.
- Delay and FX sends follow the group fader. The global delay send sets the minimum just as it does on direct lanes. FX feeds the existing Echo / BEND path. All shared returns have their own inserts, balance, levels and meters. No return can feed itself.
- Mute wins over solo. Group solo isolates the selected groups and excludes Direct and Patch AUX. Return solo keeps the effects fed and removes dry audio and AUX. Solo both a group and a return to isolate that group's send. Tails already in shared effects continue after source mute. Return mute silences the tail without clearing it.
- Routing and solo selection are live switches. Set routes before playback for clean transitions. Fader gain ramps at one unit per 5 ms. Meters show stereo sample peaks after the strip.

## Export

Choose **Include stems** and select **Stem** on each group to print. The CLI uses the same saved choices with `--stems`. All stems follow the export fade. In bus mode without an impulse the version 2 manifest identifies Direct, the selected post-insert groups, the actual shared delay, FX and Patch AUX. Sum those once. Leave out the individual lane files, which are alternate dry sources before group processing. Missing groups are recorded as null. The master also applies its own EQ, Drive, DC filter and limiter. Offline project mastering still applies only to ordinary stereo exports.

Heavy score export does not support enabled mix buses. Use native playback or WAV export.
