# Native workflow remedy verification

Implementation: `2e5f332f8103fd65de4e2ac3cd620ef5130394fd`, based on main
`92bcbdeb15caa2cb5ab80fdf17a658e6a101316e`.

## Failures addressed

| Observed behavior | Remedy |
|---|---|
| Tab moved focus into the File button, after which note entry stopped | Route tracker navigation before egui's focus traversal, acquire explicit tracker focus on cell clicks, and leave text fields, menus, dialogs and child viewports with their normal input handling |
| Ctrl+V did nothing after an internal tracker copy on Linux/X11 | Copy/Cut publish a bounded, versioned tracker block to the native clipboard; keyboard Paste imports that block. Toolbar Paste retains the private block |
| Rows 32 with Step 4 advanced into inactive row 20 hex | Navigation, selection and edits use the active length. Inactive stored cells remain intact and cannot be selected by clicking |
| A continuous modular patch remained audible at the WAV tail boundary | Expose an optional end fade, default 0/off, shared by both channels of all audio outputs. It occupies the existing output duration and leaves ByteBus CV unchanged |

## Native application checks

Built the normal release application and operated its actual window with mouse
and keyboard on Linux/X11 at 1600×1000, using Xvfb, Mesa software rendering and a
44.1 kHz stereo PulseAudio virtual sink. These checks exercise the native event
integration and export dialog. They do not establish physical-device latency
or native macOS/Windows behavior.

| Action | Observed result |
|---|---|
| Launch, press Tab, enter Q | Cursor moved to the next lane, C-5 was entered, and F1 still selected Grid |
| Edit Rows, click a tracker cell, press Tab and Shift+Tab, then enter notes | Grid regained keyboard ownership without requiring Escape |
| Set Rows 32 and Step 4; enter eight notes | Notes occupied rows 00, 04, 08, 0C, 10, 14, 18 and 1C; cursor wrapped to 00 |
| Ctrl+A twice, Ctrl+C, create another 32-row pattern, Home, Ctrl+V | Status reported a 6×32 block. Save through the project dialog and compare the stored patterns: source and destination were identical |
| Open Save As, type a path, press Tab, F3 and F8 | Tab focused Save Project. The tracker, deck and patch layout did not change while the dialog owned input |
| Open the previously GUI-authored Glass Registers session and export its chain with end fade off | WAV was byte-for-byte identical to the earlier export made by the unchanged application |
| Export the same session again with a one-second end fade | Same format and frame count; audio before the final second was identical; the final stereo sample was exactly zero |

The paired WAV exports used the song chain, four loops, a three-second tail,
48 kHz stereo and 16-bit PCM. Both contained 1,916,308 frames (39.923083 seconds).
The unfaded final sample was `[101, 1918]`; the faded final sample was `[0, 0]`.

SHA-256:

```text
Original GUI export and fixed GUI export with fade off:
c79e902609768dc723181cd0197bb363ad0846d682f4b4e316dea1d003cbc470

Fixed GUI export with one-second fade:
b347881c75985da1c8d970f92385e9030c90fecba2ad5ce03912be60f2870c1f
```

## Automated regression coverage

- Full app input frames cover startup, numeric-text-field to grid focus, immediate
  Tab after a click, note entry, selection, Escape, transport, deck shortcuts and
  Follow with one and two allowed egui passes. Project dialogs retain text input
  and normal Tab focus. Other viewports and unfocused windows retain native input.
- Clipboard tests cover native CopyText/Paste event exchange with a fresh cursor,
  all note fields, invalid text, size limits and malformed dimensions.
- Active-length tests cover lengths 1, 7, 16, 32 and 64, wrap, selection, paste,
  bulk edits, hidden-cell preservation and inactive clicks in desktop and portrait
  layouts.
- Export tests cover a continuously sounding modular patch, nonzero BEND tails,
  equal per-sample stereo/master/stem gain, unchanged prefixes, exact zero
  endpoints, byte-identical CV, PCM16/Float32 output, 44.1/48/96 kHz, default-off
  rendering and invalid fade settings.

## Local Linux gates

Rust 1.100.0; zero compiler warnings.

| Gate | Result |
|---|---|
| `cargo check -p leviathan-core --no-default-features --offline` | Passed |
| `cargo check -p leviathan-dsp --no-default-features --offline` | Passed |
| `cargo build --workspace --all-targets --offline` | Passed |
| `cargo test --workspace --offline` | 1,008 passed; 0 failed; 3 existing ignored |
| `cargo build --release -p leviathan-app --offline` | Passed |
| `python3 tools/test_bytebus_lan.py` | 4 passed |
| `python3 tools/test_bytebus_studio.py` | 9 passed |

Passing Rust tests: app 221, core 42, DSP 738, tuning integration 1, GPU 6.
Existing ignored tests are the release callback timing probe, GPU adapter probe,
and OTIS Twin NaN-frequency test. Native macOS/Windows and Android device checks
were not performed locally.
