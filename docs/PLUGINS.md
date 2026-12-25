# Third-party plugins

Patch Studio can run CLAP and VST3 instruments and effects on Linux,
Windows and macOS, and [Audio Units](#audio-units) on macOS. Plugins can also open their own windows. VST3 normalized parameters, saved state, sample-offset automation
and CV modulation are available; auxiliary buses and macro learning remain
follow-up work. Leviathan rejects saved projects that need
unsupported features rather than silently discarding those settings.

## Using one

1. Open Patch Studio (**F8**) and choose **+ Plugins**. The first time,
   Leviathan looks through the standard CLAP and VST3 folders and any folders
   in `CLAP_PATH` and `VST3_PATH`. On macOS it also asks the system for its Audio Units.
2. Pick an effect and wire its In and Out like any other module, or pick an
   [instrument](#playing-an-instrument). The menu marks each as CLAP, VST3 or Audio Unit.
3. Select the module to change its parameters (normalized ones for VST3).
   Double-click a slider to reset it. VST3 value text comes from the plug-in's
   own controller when available.
4. Choose **Open plugin window** for the effect's own controls.

## Playing an instrument

Put the tracker cursor in the lane that should play it, then pick the instrument
from **+ Plugins**. That lane now plays the plugin instead of its own voice, and the
plugin's sound returns through the lane's mixer channel.

- **Chords.** A lane plays one note at a time. Turn on more lanes under
  **Played by tracker lanes** in the inspector. They all play the same plugin, so
  four lanes give four-note chords. Turn a lane off to get its own voice back.
- **From the patch.** The **V/Oct**, **Gate** and **Vel** jacks play one more voice,
  from a sequencer module or any other source. 0 V is middle C. A gate is on
  from 2.5 V, 10 V is full velocity, and an unconnected Vel plays at 8 V.
- **Notes.** Notes start and stop on their exact sample. Rests, ratchets, nudges and
  note previews work as they do for built-in voices. When the pitch changes under a held
  gate, the new note starts before the old one ends, so synths with a legato or
  glide mode use it.
- **Muting.** Muting a lane releases its note. A seek releases every note.
- **Effects that listen to notes**, such as vocoders, get the same lanes and jacks.

Pitches round to the nearest semitone, and everything plays on MIDI channel 1.
Pitch bend, aftertouch, sustain and other MIDI controllers are not sent. An instrument's
**In** is only heard if the plugin has an audio input. CLAP instruments with several
outputs let you choose one; VST3 and Audio Units play the main output.

If an instrument that a project needs is missing, its lanes fall back to their own voices.

## Plugin windows

Each effect can have its own window open at the same time as the inspector, and
the two stay in step. Settings changed there are heard straight away and saved with
the project. Closing the window keeps the effect running; removing or reloading the
effect closes its window. Effects without a window keep using the inspector.

On Linux these are X11 windows, so a Wayland desktop shows them through XWayland, and they
are not scaled for high-density displays yet. On Windows a plugin is told the display
scale when its window opens, but not when you move the window to a monitor with another scale.

### Recording plugin controls

Open the effect window and click **Record window automation** in its Patch
Studio inspector. Start playback or arm during playback. Move a knob in the
plugin. You can arm several effects. Click **Finish automation**, stop the
transport, rewind or close the editor to finish. Save the project to keep
the take. Canvas is optional.

During recording the armed effect yields its previous parameter automation
to the editor. The first change replaces that parameter's whole curve with
its starting value at beat zero and the new moves. Untouched curves survive.
A project stores up to 64 curves per effect. Only writable global parameters
reported by the plugin are eligible. CLAP and Audio Units report native values and VST3
reports normalized values. Edits are stamped at the processing block and
CLAP can coalesce changes within a block. Successive VST3 and Audio Unit editor changes
to one parameter get separate processing blocks. Playback and WAV export
use the saved curves.

On Linux, CHOW Tape Model VST3 uses its own event loop for pointer motion.
Leviathan still hosts and resizes its window. Other VST3 editors retain the
host run loop. The bounded edit queue can reject edits if it fills.
A plugin may play changes without animating its own controls on replay.

Leviathan runs a plugin's window on its interface thread. A window that hangs will
hang Leviathan's interface too, though X11 errors from a plugin no longer end the program.

A patch can hold eight plugins, including bypassed ones.

## Current VST3 scope

The VST3 backend discovers `Audio Module Class` plug-ins in an isolated scanner,
then loads one main mono or stereo bus each way with 32-bit samples. A mono input hears
the average of left and right, and a mono output plays on both. Instruments may have no
audio input, and receive notes on their first event bus. It supplies transport time, tempo and playing state, reports plug-in
latency plus Leviathan's 64-frame bridge, and supports live and offline rendering.
Normalized parameters use the existing project edit and beat-curve format.
Component and controller state are stored in a versioned envelope and restored
before activation in Steinberg's required order. Automation points use each
frame's transport timestamp and are delivered at their exact sample offset.
Automatable, writable parameters can also receive Mod CV, audition and motion.
VST3 has no separate modulation event, so Leviathan adds the signed CV offset to
the tracked normalized base value, clamps it to `0.0..=1.0` and sends absolute points
at the same sample offsets. Removing a route restores the unmodulated base.
COM activation and destruction stay on the owner thread. The audio callback only
calls `process` with preallocated buffers, a preallocated base-value table and
fixed-capacity parameter queues; retired stages return to the owner before the
module is unloaded.

Effects with sidechains or extra outputs load too, but only the main bus is
connected: a sidechain hears silence, and extra outputs are discarded.

This slice deliberately refuses main buses with more than two channels, 64-bit
processing and macro learning. On Linux it has been tried offline with free plug-ins from Airwindows,
CHOW, LSP, NIH-plug and Surge XT, but not with commercial ones. Leviathan opens both
`.vst3` folders and single-file `.vst3` plug-ins on Linux and Windows. On macOS it loads the
executable named in the bundle's `Info.plist` and hands the plug-in its bundle reference.

The integration fixture includes an original, resource-free stereo gain effect with
one normalized Gain parameter and component/controller state. CI builds it as a
real `.vst3` binary/bundle on all three desktop systems and checks independent
channel gains, the 64-frame delay, parameter edits, state restoration,
sample-offset automation, signed CV transitions, combined automation/modulation,
audition and motion route removal, and retirement.
A second
class in the same file repeats the gain with habits found in shipping plug-ins: extra
buses, refused optional calls, an out-of-range default and a controller that saves
no state of its own. The third is a small instrument with no audio input or
controller, which checks note timing, chords and release after a seek. The fourth
is a gain that insists on mono.

Surge XT 1.3.4 was also played offline on Linux in both formats: single notes, chords,
legato, release and seek.

## Audio Units

**This has only been type-checked so far, never run on a Mac.** CI on macOS has
tests for it that use Apple's own delay, low-pass filter and DLS synthesizer.

macOS keeps a list of installed units, so there are no folders to search and nothing
is run to list them. Effects, music effects and instruments appear in **+ Plugins**.
A project stores a unit under its type, subtype and maker codes, such as
`aumu dls  appl`, and only opens it on a Mac.

- **Audio.** One main mono or stereo bus each way with 32-bit samples. Sidechains hear
  silence and extra outputs are not played.
- **Notes** go out as MIDI on channel 1 at their exact sample, to instruments and music effects.
- **Parameters** use the unit's own ranges, units and value names. Curves and Mod CV move
  a parameter within a block if the unit says it can ramp. Otherwise Mod CV moves
  once per 64-sample block, and a curve step may land up to a block early.
- **Mod CV.** An Audio Unit cannot tell a modulated value from its setting. Leviathan remembers
  the setting, shows it in the inspector and saves it with the project. The unit's own
  window does not follow CV or curves.
- **Settings** are the unit's own preset data, stored as a binary property list.
- **Window.** The unit's Cocoa view, or the system's plain list of controls if it has none.
  Moves made there are saved and can be recorded.

Units that only generate sound, process MIDI or work offline are not listed.

### Version 3 units

Version 3 units, the kind that come inside an app, are listed like any other. macOS
creates those with a window of their own in the background, so the inspector shows
**Loading…** for a moment while you carry on working. You can remove the node or open another
project meanwhile. If the unit is not ready after 30 seconds, the inspector says so and offers
**Try again**. An export waits for them as long, and the interface stands still until they are ready.

- **Tests.** The macOS tests load Apple's own delay this way. No real version 3 unit has been tried yet, and
  their windows have never been opened: that code has only been type-checked.
- **Window.** It comes from the unit's own process, so it can take a moment to appear. After ten
  seconds without one you get the system's plain list of controls. A unit that later
  changes only its preferred size, not its view, keeps the old window size.
- **Isolation.** See [below](#when-a-plugin-misbehaves).

## Modulating a parameter

Connect a tracker velocity, LFO or envelope to **Mod CV**. In the effect's
inspector, choose a **Mod CV destination** and adjust **Depth at 10 V**.
One parameter per effect can receive modulation. For CLAP, the menu lists
writable parameters that advertise native modulation. For VST3, it lists
automatable, writable normalized parameters, and for Audio Units, writable ones that may change in real time. Some effects have no targets.

Depth is signed. At +10 V, a depth of −0.25 subtracts a quarter of the
parameter range from the knob setting. VST3 offsets are normalized and the
result is clamped to `0.0..=1.0`. Inputs are limited to ±10 V. Unplug the cable
or choose **Unassigned** to hear the base setting again. Changes carry their
sample position inside the block. The project saves the parameter ID and depth,
so reordering controls won't change the target.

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

Each CLAP or VST3 file is examined in a separate process, so one that crashes or hangs while
being listed is skipped and named at the bottom of the menu. Once loaded, a
plugin runs inside Leviathan, and a crash there takes Leviathan with it.

The exception is an Audio Unit that shows **Loading…** as it loads. Leviathan asks macOS to
run it in a process of its own, sound and window both, so that a crash there should
only silence that unit. macOS treats this as a request and may not grant it. All
other Audio Units load the ordinary way, and older ones run inside Leviathan.

If a plugin reports an audio processing error, the export stops and names
the failing node. Bypass or remove that node before trying again.
