# Workspace and presentation review

Implementation base: `d775651` (merged main, including the Séance scheduling fix).
This pass follows a native Linux review at 800×600, 1024×768, 1280×600,
1280×840, and 1920×1080.

## Reproductions addressed

| Reproduction | Previous behavior | Implemented behavior |
| --- | --- | --- |
| Default Voice view → F8 at 1280×840 | Voice and patch side panels left about 220 pixels for the tracker. | Voice uses a resizable drawer below the tracker; all six lane headers remain visible. |
| Grid + empty split → first Séance starter | Selecting the node grew the patch panel from about 640 to 815 pixels. | Complete parameter controls wrap within bounded rows, preserving the divider. |
| Scroll tracker to lower rows | Lane names and mute/solo scrolled out of view. | The fixed header and row body share horizontal coordinates; only the rows scroll vertically. |
| Follow a starter patch in split view | One endpoint rail was offscreen, with no overview/zoom control. | Fit patch shows the graph; 100%, Focus selected, zoom, and background pan support detailed wiring. |
| Shrink the patch window vertically | A forced 240-pixel canvas cramped the inspector. | A draggable separator and proportional minimum allocations share the remaining space. |
| Focus detached patch window → F8 | Only transport shortcuts were handled there. | Layout and transport shortcuts work in either native window. |
| Open/dismiss a precise mixer value | Raw decimals dominated the mixer UI. | Percent and L/C/R formatting retains the original float unless the user edits it. |
| Open Waveform without a source | Most of the workspace was blank. | A visible WAV drop area explains import and trim/split actions. Loaded waves show marker labels and a time ruler. |

## Presentation and input

The shared dark theme increases body, small, and monospace text sizes and gives
headings, controls, selection, and actual warnings distinct emphasis. The patch
header no longer displays a permanent warning-colored runtime banner. Runtime
rejections and Séance latency/bypass/parallel-path disclosures remain available.

File and MIDI configuration are grouped, while Save, export progress, transport,
tempo, meters, and audio status remain visible. Audio details open on a click or
tap, and MIDI repaint scheduling remains active with its menu closed. SoundLink
retains its active/error state in the closed menu label.

The sample-loading, note editing, project serialization, audio command protocol,
DSP, stereo paths, and pan law are not redesigned by this pass. Pan/zoom/focus are
private view state and do not serialize into the patch graph. Node dragging still
edits saved graph coordinates as before.

## Targeted regression coverage

- All four starter patches, every selectable node, and split widths at 800, 1024,
  1280, and 1920 pixels: selecting nodes preserves the split and reserves tracker space.
- Fit/zoom/focus preserve the saved patch settings; transformed port clicks,
  cable previews, and node dragging remain aligned, and dragging a node does not pan the view.
- Fixed lane headers and mute interaction after vertical scrolling, matching
  header/body horizontal movement, and cursor reveal on both axes.
- Voice and Mixer drawers retain all six headers at laptop widths and in a narrow
  desktop window.
- First-frame portrait keys and landscape thumb rails reserve their actual touch
  target heights; portrait context height accounts for keyboard and safe-area space.
- Mixer rendering/focus/blur preserves exact float values; explicit percentage
  input retains precision beyond its rounded presentation.
- Audio details open without relying on hover; existing modal, sampler,
  playback-follow, and project tests remain required.
- Open File, MIDI, Audio, SoundLink, Patchbay, and palette menus block workspace
  and transport shortcuts until dismissed. Palette state does not trap shortcuts
  after a view is hidden, restored, moved, or skipped for several frames.
- SoundLink stays visible when Chain/Queued transport labels appear or disappear;
  those optional labels do not change later menu widget identities.

## Validation

The two `--no-default-features` checks, workspace all-targets build, and workspace
tests pass locally with zero compiler warnings. The workspace suite reports
914 passed and 3 intentionally ignored tests, including the GPU shader contract
integration test. Dependencies were resolved from the cached registry with
`--offline` and Rust 1.100.1.

Native verification uses the actual app with Xvfb and software Vulkan. It covers
split workspace sizing, fixed tracker headers, starter selection, Fit/Focus,
detached-window shortcuts, menu capture, mixer presentation, and empty/loaded WAV
views. The review runner has no audio output device; these
screenshots and interaction checks are not a listening or hardware-latency test.
Android safe-area/layout tests exercise its dedicated code path; no physical
Android device is available in this environment.
