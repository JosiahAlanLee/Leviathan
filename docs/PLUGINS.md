# Third-party plugins

Patch Studio can run CLAP effects you have installed, on Linux, Windows and
macOS. Instruments, plugin windows, VST3 and Audio Units are not supported yet.

## Using one

1. Open Patch Studio (**F8**) and choose **+ Plugins**. The first time,
   Leviathan looks through the standard CLAP folders and any in `CLAP_PATH`.
2. Pick an effect and wire its In and Out like any other module.
3. Select the module to change its parameters. Double-click a slider to reset it.

A patch can hold eight plugins, including bypassed ones.

## Saving and sharing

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
inspector shows the total. Leviathan does not delay other paths to match: mixing
a plugin's output with the dry signal can sound comb-filtered.

## When a plugin misbehaves

Each file is examined in a separate process, so one that crashes or hangs while
being listed is skipped and named at the bottom of the menu. Once loaded, a
plugin runs inside Leviathan, and a crash there takes Leviathan with it.
