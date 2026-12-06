# Tracker Keyboard Shortcuts

| Action | Shortcut |
| :--- | :--- |
| Pause / resume transport | `Space` |
| Play edited pattern from the cursor row | `Shift+Space` |
| Context deck | `F1` Grid · `F2` Voice / Trig · `F3` Mixer · `F4` Routing · `F5` Samples · `F6` Scene · `F7` Song |
| Save / Save As / Open project | `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+O` (`Cmd` on macOS) |
| Navigate cursor | `Arrows`, `PgUp`/`PgDn` (±16 rows), `Home`/`End`, `Tab` / `Shift+Tab` |
| 2+ octave piano note entry | `Z S X D C V G B H N J M` (lower) & `Q 2 W 3 E R 5 T 6 Y 7 U I 9 0 O P` (upper) |
| Base octave / edit step | `-`/`=` (octave), `[`/`]` (step `0..=16`) |
| Hex velocity (`00`..`7F`) & `AIR` | `0`..`9` / `A`..`F` on `VEL` column; `` ` `` inserts `AIR` trigger |
| Rectangular block selection | `Shift + Arrows`, `Shift + PgUp/PgDn/Home/End`, `Shift + Click`, `Ctrl+A` (active lane → active pattern), `Esc` |
| Undo / Redo (64 steps) | `Ctrl+Z` / `Ctrl+Y` or `Ctrl+Shift+Z` (`Cmd` on macOS) |
| Copy / Cut / Paste block | `Ctrl/Cmd+C` / `Ctrl/Cmd+X` / `Ctrl/Cmd+V` |
| Clear / Wipe locks | `Delete` (clear notes) / `Shift+Delete` (clear notes + `SoundLock`s) |
| Semitone / Octave transpose | `Ctrl + Up/Down` (±1 semitone) / `Ctrl + Shift + Up/Down` (±12 semitones) |
| Per-lane Mute / Solo / Clear all | `Alt + 1..8` (mute), `Alt + Shift + 1..8` (solo), `Alt + 0` (unmute/unsolo all) |

Click a tracker cell to give the grid keyboard focus. `Tab` / `Shift+Tab` cycle through all eight lanes, and arrows navigate the grid. Text fields, open menus and dialogs keep their own keyboard input.

Navigation, note entry, selection and block edits honor **Rows**, the pattern's active length. Reducing **Rows** preserves the inactive cells; increase it again to select and edit those cells.

**Preview edits** auditions explicitly entered notes while paused (on by default). Deletes, velocity changes, paste and running playback do not trigger previews. **Audition step** hears the selected active note without editing it or moving the cursor. See [entry and capture workflow](FLOW_ENTRY_CAPTURE.md).

Copy and Cut write a versioned Leviathan tracker block to the system clipboard. Keyboard Paste accepts valid tracker blocks and ignores unrelated text. The toolbar's **Paste** button continues to use the last block copied within the app.
