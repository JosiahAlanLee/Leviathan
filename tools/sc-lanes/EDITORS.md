# Native CLAP editors in Canvas on Linux

[Canvas PR #1](https://github.com/JosiahAlanLee/symbios-canvas/pull/1) supplies the launcher and the two X11 parent windows. Leviathan hosts the actual CLAP instances, pumps their UI events on the main thread, and saves automation in the project. Use an X11 display with room for a 1360 × 865 client at normal scaling. Install Python 3, xdotool and libX11.

Build Leviathan with `cargo build --release -p leviathan-app --bin leviathan-app`. Build Canvas and its CLI in the fork. Set `CLAP_PATH` if your effects are outside the normal search paths. Use a copy of a project with Airwindows Consolidated on patch node 3 and CHOW Tape Model on node 4. The numbers are graph node IDs, independent of the tracker lanes. The slots are fixed at 600 × 600 and 720 × 620. The examples below assume Galactic is selected. Changing the Airwindows algorithm can change what the controls mean.

```sh
python3 /path/to/symbios-canvas/scripts/editor_board.py \
  --canvas /path/to/symbios-canvas/target/release/canvas \
  --host "$PWD/target/release/leviathan-app" \
  /path/to/song.leviathan.json
```

1. Start playback in Leviathan. On a fresh project, teach Colour its targets first. The Return Current test used Galactic Brightness, Tape Drive and Tape Saturation.
2. To teach another range, leave recording off. Set the knob to the desired start value, enable Learn macro, move it to the desired end value and disable Learn. Move several knobs in one pass to link them. Downward moves invert the response. Returning to the starting value during Learn removes that mapping.
3. Enable Record editor movements during playback. Drag native knobs or Colour. Disable recording before the transport loops or rewinds. Each touched parameter replaces its previous curve. Untouched curves stay in the project.
4. Save As in Leviathan alongside the source project to retain relative media paths. Rewind for playback. Export uses the resulting parameter values on the audio block timeline. The macro ranges and individual parameter curves travel with the project. The plugins themselves must remain installed.
5. Quit Leviathan first. The launcher will close its Canvas. Closing Canvas early destroys the native window parents.

## Integration details

The launcher sets `LEVIATHAN_CANVAS=1`, `LEVIATHAN_CANVAS_PROJECT`, the private Canvas socket and the decimal X11 parent IDs `LEV_EDITOR_3` and `LEV_EDITOR_4`. The host reads the `editors` board in session `leviathan`. The launcher owns the parent windows for the lifetime of the host.

Each plugin supports up to 64 mapped parameters and 64 recorded curves. The host records absolute global CLAP values at block boundaries and holds the last value between points. It stores ranges and curves by parameter ID. Offline rendering needs the same plugins and media but does not need the Canvas board. Native Wayland embedding and resizable slots are outside this prototype.
