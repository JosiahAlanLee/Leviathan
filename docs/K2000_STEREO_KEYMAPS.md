# K2000 stereo keymap gate

Based on the K2000 Series Musician's Guide, printed pp. 6-15 and
6-20 ([KEYMAP stereo](https://www.midimanuals.com/manuals/kurzweil/k2000/series_musicians_guide/k2000_series_musicians_guide.pdf#page=57),
[OUTPUT configurations](https://www.midimanuals.com/manuals/kurzweil/k2000/series_musicians_guide/k2000_series_musicians_guide.pdf#page=62)).
The stereo setting introduces two keymaps and independent output pan
positions, consuming two sample voices for each stereo layer.

## Implemented

MultiChannelPool now supports polyphonic stereo keymaps with a
single-output algorithm. Each side has independent PCM position, loop
state, DSP/filter, and oscillator state. Keymap1 and Keymap2 are
rendered through the same algorithm and page definitions, using shared
channel globals, gain and pan mode but independent pan positions
(upper_pan for side 1, lower_pan for side 2). There is no added gain,
normalization, or summing before the DSP paths.

Use two distinct mono PCM bank IDs for the two sides of a stereo
recording; each bank has its own region and source rate. The existing
memory API has no native stereo sample object, so the same PCM bank ID
for both sides is rejected, not silently copied. Generated keymaps can
also be paired. This does not implement a stereo file importer.

Two sample slots are admitted together, or neither is admitted. Both
are protected during the same note event. Stealing either side evicts
both sides, including when a mono retarget needs capacity. Admission
statistics count sample-voice units (2 for stereo), not logical layers;
the legacy active_layers name is preserved for compatibility.
A three-slot remainder cannot admit two stereo layers. Stealing may
free one more slot than needed rather than leave half a stereo pair.

## Explicit limits

Stereo monophonic programs, split-output stereo algorithms (which
require four pan positions), and stereo Live Input remain unsupported
in the new host. The legacy K2000Voice, LayerPool, and MonoProgram
interfaces are not changed by this patch; do not treat the old
K2000Voice stereo flag as true stereo. No sample root mapping,
release-triggered layers, tracker/rack/FFI or project changes.

Tests cover independent PCM sides with opposite fixed pans, atomic
admission and stealing, full 24-slot capacity, and odd-capacity
overflow. Existing mono regression coverage remains. No Rust
toolchain in the editing environment; run workspace, no_std and
Android CI.

## Frontend boundary

The intended desktop layout is a tracker on the left monitor and a
patching interface on the right monitor, while Android retains a
single-screen interface. Keep engine and patch/control state
independent of window arrangement. The desktop patch editor and
Android screen should consume the same validated program model and
control API; do not duplicate DSP state per window. This change
does not implement either UI or alter Carbon's frontend work.

Next: finish stereo mono/split output and shared sample-root model;
K2600 Triple routing must operate on internal signals, not panned
stereo output. KB3 and KDFX can be reviewed in independent modules.
