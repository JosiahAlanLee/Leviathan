# Third-party plugins

Patch Studio can run CLAP effects you have installed, on Linux, Windows and
macOS. Instruments, plugin windows, VST3 and Audio Units are not supported yet.

## Using one

1. Open Patch Studio (**F8**) and choose **+ Plugins**. The first time,
   Leviathan looks through the standard CLAP folders and any in `CLAP_PATH`.
2. Pick an effect and wire its In and Out like any other module.
3. Select the module to change its parameters. Double-click a slider to reset it.

A patch can hold eight plugins, including bypassed ones.

## Modulating a parameter

Connect a tracker velocity, LFO or envelope to **Mod CV**. In the effect's
inspector, choose a **Mod CV destination** and adjust **Depth at 10 V**.
One parameter per effect can receive modulation. The menu lists writable
parameters that advertise native CLAP modulation. Some effects have none.

Depth is signed. At +10 V, a depth of −0.25 subtracts a quarter of the
parameter range from the knob setting. Inputs are limited to ±10 V.
Unplug the cable or choose **Unassigned** to hear the base setting again.
Changes carry their sample position inside the block. The project saves
the parameter ID and depth, so reordering controls won't change the target.

## Saving and sharing

A save includes slider changes still waiting for the audio thread.
A project stores each plugin's ID, name, file name and settings, not the plugin
itself and not the folder it was in. If a plugin is missing, its module passes
audio through, keeps the settings, and says what it needs.

WAV, stem and movie export run their own copies of the plugins. An export stops
with a message if one is missing; bypass or remove the module to go ahead. Some
plugins use randomness, so two exports may differ slightly. Heavy export does
not support Patch Studio graphs, and so not plugins.

## Timing

Leviathan renders one sample at a time and plugins work in blocks, so every
plugin adds 64 samples (1.3 ms at 48 kHz) plus any delay of its own. The
inspector shows the total for that effect. Patch Studio delays shorter
audio paths at node inputs, lane returns and the master auxiliary return.
Dry lanes wait for the longest connected output path. Bypassed and missing
plugins contribute zero latency. Changing the routing replans the delays.
A transport restart clears the delay lines and resets the effects.

Compensation preserves relative timing and adds monitoring latency. It
does not shift the export start or extend the requested duration. Allow
room at the end for tails. Musical delays, feedback wires and control
signals keep their own timing. The host reserves space for up to 8,192
samples per effect including the bridge. A plugin exceeding that limit
shows a load error. Reload an effect if it requests a latency change.

## When a plugin misbehaves

Each file is examined in a separate process, so one that crashes or hangs while
being listed is skipped and named at the bottom of the menu. Once loaded, a
plugin runs inside Leviathan, and a crash there takes Leviathan with it.

If a plugin reports an audio processing error, the export stops and names
the failing node. Bypass or remove that node before trying again.
