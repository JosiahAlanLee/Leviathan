# Leviathan for VCV Rack

One module that joins the [Leviathan](https://github.com/JosiahAlanLee/Leviathan) tracker to VCV Rack 2 on the same computer. Leviathan plays Rack from its eight lanes and sends its audio over; Rack sends audio, CV, mutes and transport back.

Both programs share a small piece of memory with one entry per audio sample. A note's gate, its pitch, the bus word and the sound Leviathan made for it reach Rack on the same sample.

![The Leviathan module](docs/panel.png)

## Start

If you used the first preview, update both the module and Leviathan. The [version 2 link](docs/LINK_FORMAT.md) keeps each buffered CV with its original destination when you change the patch. Existing Rack patch settings still work.

1. Install the plugin (below) and add **Leviathan** to a Rack patch.
2. Open Leviathan. The module's **LINK** light comes on within a second, and the SoundLink menu in Leviathan reads **SoundLink · Rack**.

There is nothing to connect or configure. The link closes when the module is removed. To stop Leviathan looking for Rack, untick **VCV Rack** in its SoundLink menu.

You will hear Leviathan twice if you also patch MIX to your speakers. Choose **Hear Leviathan only through Rack** in the module's menu; its own output comes back if Rack closes.

## From Leviathan

| Jack | Signal |
|---|---|
| CLOCK | 10 V pulses, half on. Four per beat; *Clock* in the menu offers 1 to 32 |
| RESET | 1 ms trigger when the song starts or goes back to the start. Loops do not trigger it |
| RUN | 10 V while the song plays |
| V/OCT | Eight channels, one per lane. C4 is 0 V |
| VEL | Eight channels, 0–10 V, held until the next note |
| GATE 1–8, GATES | 10 V gates, singly and as one cable. Muted lanes stay low. A note that restarts while its gate is open gets a 1 ms gap *before* it, so envelopes restart on time |
| BUS OUT | ByteBus: bits 0–7 on channels 1–8, clock on channel 9 |
| Z, ROLL, FDBK | The visual automation lanes |
| LANES L, LANES R | Eight channels, each lane's audio after its fader and effects |
| MIX L, MIX R | The master mix |

Audio is ±5 V at full scale. Lanes that play SuperCollider, a sample or a plugin come across like any other, so Leviathan can carry a SuperCollider stream into Rack while its other lanes play a modular through Rack's Audio module.

Notes played live from a MIDI keyboard into Leviathan reach the gates too.

## To Leviathan

| Jack | Use |
|---|---|
| PLAY, RESET | Triggers, the same as the buttons |
| IN L, IN R | Audio into one of Leviathan's lanes, before its effects, sends and recorder. L alone is mono. Choose the lane in the menu |
| CV 1–4 | 0–10 V over a control's whole range, while patched: Morph, or a lane's macros, level, pan and sends. A control the score is automating keeps following the score |
| BUS IN | A byte, read continuously, or on channel 9's rising edge if the cable has one |

*BUS IN* in the menu sets what the byte does:

- **Mutes lanes 1–6, FILL on bit 7**: the same layout as Gorgon's BUS IN.
- **Mutes lanes 1–8**
- **Drives ByteBus voices**: replaces the tracker word that BBUS, Lookup and captured-frame scanning read.

Mutes and FILL add to what is set in Leviathan and clear when the cable is pulled.

Avoid patching MIX back into IN: the lane is part of the mix, so it feeds back.

If a patch has two Leviathan modules, both send out but only the first is listened to. The other shows OUTPUTS ONLY.

## Latency

The two programs keep separate audio clocks, so the module plays Leviathan a little behind. *Latency* in the menu sets how far: 20 ms to begin with, 5 to 60 ms offered. If Leviathan's audio arrives late, the module holds, counts a gap on the display, and keeps a longer distance from then on. Everything from Leviathan is delayed equally, so notes and audio stay together. That includes any delay from plugins in Leviathan's patchbay. **NO AUDIO** on the display means Leviathan is open but its audio device has stopped.

Set both programs to the same sample rate if you can: audio then passes through unchanged. At different rates it is interpolated.

## Machinemodule and Monomodule

Leviathan can play the emulated Machinedrum and Monomachine from [DSP_Emulation](https://github.com/JosiahAlanLee/DSP_Emulation) with no cables:

1. Place **Machinemodule** (2.2.4 or later) or **Monomodule** (2.1.1 or later) against Leviathan's right side.
2. Load your own Machinedrum or Monomachine OS from its menu, and leave its TRIG input unpatched.
3. Its blue light comes on when the link is up.

Right-click the Leviathan module and open **Track routing**. Set each of the six instrument tracks to any of lanes 1–8 or **Off**. Pitch, velocity, gate and note locks follow the lane. Machine IDs stay with their destination tracks. You can layer two machines by giving both tracks the same lane. A switch between held notes briefly lowers that track's gate so the new note can start.

For an eight-lane split, place two Leviathan modules in Rack, each with its instrument immediately to the right. Choose **Split · lanes 1–4** beside Monomodule and **Split · lanes 5–8** beside Machinemodule. Both presets leave tracks 5 and 6 off. Both modules transmit even when one shows OUTPUTS ONLY. Only the owner sends audio, CV or transport back to Leviathan. Wait for both instruments' READY lights and both links before pressing Play.

The assignments save with the Rack patch. Older patches retain their contiguous banks. Use the three six-lane presets to restore those layouts. Hardware round-trip measurement temporarily sends its test pulse to track 1.

- **Notes:** each gate is a hit, with its pitch. Machinemodule ignores pitch, and Monomodule has no velocity. Muted lanes stay silent, notes played live into Leviathan count, and stopping the song ends every note.
- **Machines:** *Machines* in Leviathan's menu gives each track a machine by its Elektron ID, saved with the patch. The instrument's own menu lists the IDs. Tracks left alone use the machine set on the instrument, which for Machinemodule is one machine for all of them. Leviathan's own machine locks don't cross over, because they number different machines.
- **Locks:** a step's eight parameter locks set SYN 1–8 for that note, with Leviathan's 0–1 as 0–127. The next note without locks is back to the machine's defaults. A lane's knobs in Leviathan aren't sent.

Both instruments sound about 24 ms after their gate. To line Leviathan's audio up, raise *LANES and MIX wait*, or patch the instrument's output to IN L and measure: the pulses play its track 1.

Only one instrument can be linked to a Leviathan module.

## Timing

Four things can sound at different times: Leviathan's own output, its audio inside Rack, instruments in Rack, and hardware played through an interface such as an ES-3. The slowest can't be hurried, so the others wait for it. The settings are in the module's menu and are saved with the patch.

**LANES and MIX wait** (0–100 ms) holds back Leviathan's audio in Rack while notes, gates and clock leave as before. A drum module played by a gate comes back into Rack late by the interface's round trip, and this lines Leviathan's audio up with it.

The module can measure that round trip:

1. Stop the song.
2. Patch GATE 1 to the interface output, and bring it back from the interface input to IN L. A plain cable between the interface's jacks gives its own delay; a drum module in between adds the drum's.
3. Choose **Measure hardware round trip**. Five pulses go out and the display shows the time, already set. If the return is missing, noisy or uneven it says so and changes nothing. A sound with a slow attack measures late.

Leviathan doesn't hear the pulses. Its other gates stay low until the measurement ends.

**Leviathan's own output waits** (0–250 ms) holds back what Leviathan plays through its own audio device, for when you listen to it beside Rack. Set it by ear: with the same drum on both, raise it until they sound like one. It ends when Rack closes. Leviathan's pictures, recordings and bounces don't wait.

For MIDI hardware, Leviathan's MIDI output has its own timing offset.

Audio sent into IN L and R arrives in Leviathan late by the round trip, and no setting here moves it earlier. To record hardware against Leviathan, record the two in Rack, or shift the take afterwards.

## Install

Build with the [Rack 2 SDK](https://vcvrack.com/manual/Building):

```bash
make -C rack RACK_DIR=/path/to/Rack-SDK
make -C rack install RACK_DIR=/path/to/Rack-SDK
```

The module's code is BSD-3-Clause and original to this repository; it uses only Rack's public plugin API, and `src/sound-link.hpp`, Gorgon's published BSD-3-Clause packet layout. [LINK_FORMAT.md](docs/LINK_FORMAT.md) describes the shared memory.
