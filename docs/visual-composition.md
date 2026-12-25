# Visual composition clock

Composition mode makes visual simulation follow audio sample time. It does not
make an entire live feedback performance repeatable: GPU readback arrival, live
MIDI, external ByteBus input, live edits, and independently running instruments
remain inputs to that performance.

The **Visual clock** selector is in the Scene deck and in the inspector for a
visual control column. The setting is saved with the project. Existing projects
default to **Free running**. See [Control lanes](control-lanes.md) for authoring
Set, Ramp, Return, and Reset cells.

## Free running and Composition

| Behavior | Free running | Composition |
| --- | --- | --- |
| Simulation clock | Existing UI-time feedback cadence, at most one step per repaint slot | Audio-owned 60 Hz simulation ticks |
| Slow presentation | Missed display slots are skipped | Every queued simulation tick is processed in order, within the queue limit |
| Transport pause | Existing feedback passes continue; visible motion depends on the shader inputs | No new simulation ticks; the current field and frame index hold after queued work catches up |
| Transport restart | Existing Free behavior and explicit visual Reset actions | New epoch clears feedback, resets the audio scope history, and starts a fresh visual sequence |
| Scalar controls | Overlay current CV-derived visual inputs | Overlay the CV inputs and visual morph captured at each fixed tick |
| Audio analysis and optical scan | Current received analysis and effective scan settings | Captured analysis uniforms, reactive switch and effective scan settings from the same tick |
| Live GPU return | Existing probe/readback route | Route remains connected; its readback timing is explicitly disclosed |

Free uses the original render function. With identical CV, audio scope, time,
and probe inputs and no authored visual controls, its uniform mapping, missed-slot
policy, short-gate accumulation, and feedback step are unchanged.

Live Composition requires a running audio device. The offline UI-only clock does not
provide a replacement fixed-sample visual stream. Selecting Composition with no
audio device displays a request to start audio.

## What a simulation tick contains

The audio worker observes every sample after adding that sample to the scope
tap. It publishes a fixed-size snapshot at tick
`floor(sample_position * 60 / sample_rate)`. On a fresh transport, tick zero
captures the first playing sample. Later tick boundaries are
`ceil(tick * sample_rate / 60)`, so rates that are not divisible by 60 do not
accumulate fractional-clock drift.

Each snapshot contains its stream epoch, tick number, audio sample position,
sample rate, current `CvFrame`, and the waveform/band `AudioScopeSnapshot` from
that point in the audio stream. It also retains the ten visual parameters' active
A/B morph entries and effective fader amount, the 32-byte audio analysis uniform
block, and optical scan mode/position/spread/threshold after score and morph
resolution. Later knob, bank or reactive-toggle edits cannot replace the inputs
of an older queued tick. Scanner guides follow the last presented tick.
The shader's `frame_index` comes from this tick, and its `beat` comes from the
captured CV. UI time does not advance either value.

Gate peaks and visual Reset pulses accumulate between snapshots. A brief gate or
a one-sample Reset is therefore not lost between display ticks. Scalar controls
are sampled at the tick itself. A Set followed by Return entirely between two
visual ticks can have no visible intermediate state. Visual scheduling has a
60 Hz resolution; it is not sample-by-sample image rendering.

The queue producer copies preallocated storage and uses a single-producer,
single-consumer ring. It does not allocate, lock, perform I/O, or wait for GPU
work. The scope and additional inputs are assembled only when a tick is due and the ring has
space. The host retains the consumer and stops the audio stream before releasing
its owners. Installation is once per audio device; stream replacement would
need its own retained-owner handoff.

The software fallback keeps these same inputs and scan settings, but its built-in
CPU feedback renderer does not implement the optional WGSL audio analysis block.
The hardware shader path receives the retained block for each tick. Live shader
assets and live GPU/optical return arrival remain external inputs; the snapshot
queue is not an offline recording of those feedback paths. See
[optical capture/export limits](OPTICAL_REVIEW_FIXES.md) before rendering a live
optical performance offline.

## Catch-up, overload, and recovery

The queue holds **256 snapshots**, about **4.27 seconds** of unused headroom at
60 Hz. A presentation update processes at most **eight simulation ticks**. The
GPU path also limits composition work to **16 outstanding submissions** and
polls completion without waiting for a fence. A presentation can show the most
recent completed tick after several intermediate feedback passes; it does not
need to present all of those passes separately.

If the queue fills, audio continues. Composition freezes its displayed field and
shows **“Visual timeline overflow or missing audio input. Reset transport to
restart Composition.”** It does not silently skip feedback steps or invent
missing audio textures from the latest available input. A missing audio
observation or discontinuous tick sequence is likewise an invalid run.

Use the transport **Reset** control to establish a new epoch and restart. The
consumer discards the invalid backlog to make room. Changing modes also starts a
new epoch, but it cannot reconstruct the lost history. If the renderer cannot
sustain the selected shader, choose a less expensive shader before restarting.
Audio never waits for visual catch-up.

A restart also works when the previous epoch still fills the queue. A fixed
256-tick buffer, allocated when the stream is created, retains the new epoch's
first ticks until the consumer drains the old queue. The
callback then transfers at most one retained tick per audio sample, in order,
including during pause. The new epoch is still limited to 256 unconsumed ticks
across its retained buffer and queue; waiting too long still reports overflow.
Another restart discards only the superseded epoch's pending ticks. Regressions
cover a full stale queue, delayed retirement, pause during handoff, repeated
restarts, and the unchanged overflow limit after retirement.

## Reset, pause, and seeking

Ordinary rows and ordinary parameter changes preserve the visual feedback state.
They do not reset the field. A visual **Reset** cell clears the current feedback
history at its next scheduled visual tick, while retaining scalar overlays.
Parameter zero is the explicit field Reset target; Reset on another visual
target has the same field-wide meaning. Visual **Trigger** is unsupported because
the existing shaders have no shared trigger operation.

A transport restart, fresh row audition, project replacement, visual mode change,
or sample-clock epoch change establishes a new visual epoch. Stale snapshots from
the preceding epoch are discarded. Resetting feedback does not reseed audio
instruments or rebuild shader assets. Those operations are separate from the
visual controls.

During pause no new composition snapshots are produced. Already queued ticks can
finish, after which repainting holds the field and frame index. Resuming continues
the sequence. A mode change into Composition midway through playback starts from
a clear field at that audio timestamp. A fresh row audition also starts from a
clear field at the selected row's beat. Neither operation reconstructs the
feedback history that would have led to that position during continuous play.

Exact seeking through a stateful A/V performance needs replay from a known
starting point or checkpoints. Checkpoints, prepared scene/plate changes, and a
timestamped shader-asset change stream are follow-up work, not features of these
scalar control lanes.

## Visual targets and existing shader meanings

Visual controls use the existing **64-byte `VisualUniforms` ABI**. Existing WGSL
shaders keep the same field layout and bindings. A control is an affine overlay
`base * base_mix + offset`; Return restores the current CV base. The base remains
live rather than being copied into a separate saved visual knob.

| ID | Editor target | Range | Base / existing field |
| --- | --- | --- | --- |
| 1 | Zoom | 0–1 | Current row `z_v / 10` → `z_norm` |
| 2 | Roll | −1–1 π radians | `roll_v / 5` → `roll_rad` after multiplication by π |
| 3 | Feedback | 0–0.98 | `feedback_v / 10` → `feedback_norm`; a shader may impose its own lower ceiling |
| 4 | Red pulse | 0–1 | First gate → `gate_energy.x` |
| 5 | Grid X / polar blend | 0–1 | Second gate → `gate_energy.y` |
| 6 | Grid Y | 0–1 | Third gate → `gate_energy.z` |
| 7 | Blue accent | 0–1 | Fourth gate → `gate_energy.w` |
| 8 | Field M / feedback twist | −5–5 V | First pitch → `pitch_norm.x` |
| 9 | Field N | −5–5 V | Second pitch → `pitch_norm.y` |
| 10 | Byte pattern | 0–255, rounded | Eight ByteBus bits → `byte_mask`; an active shader-bus input is the base when routed |

Zoom, Roll, Feedback, and Byte pattern are consumed by the built-in shaders.
The remaining fields have scene-dependent effects. For example, the Möbius shader
uses gates for color accents and grid frequencies, while the Chladni shader uses
the first two pitches in its standing-wave geometry. The current Aquifer shader
does not consume all of these gate/pitch fields. A custom WGSL shader can use or
ignore any existing field. The software fallback remains its existing feedback
renderer; it does not execute arbitrary WGSL or reproduce every built-in scene.

The full-screen Aquifer shader's procedural swarm is still distinct from the
patch module's physics telemetry. Fixed timing and visual parameter locks do not
add a new connection between those two visualizations.

## Live GPU-to-audio feedback

Composition keeps the existing probe route active, samples at most once per
pending request, and returns replies through the existing audio command path.
It does not silently mute a connected GPU return. The UI states that audio still
depends on readback arrival when this route is in use.

A UI stall can delay probe sampling, change which request reaches a rendered
frame, and change when the audio thread latches the reply. Catch-up rendering
uses the currently pending live probe request; the visual snapshot queue is not
a recording of probe requests or replies. Consequently the supplied inputs of a
closed audio/visual feedback loop can differ after a stall, even though each
queued simulation tick is executed.

Use the existing shader-return recording and export replay path when a repeatable
audio or movie export needs those returned bytes. Screen recording follows live
presentation timing. Offline movie export renders every simulation tick.

## Verified scope

Automated software/headless tests cover:

- 60 Hz boundaries at 48,000, 44,100, and 44,101 samples per second.
- Retention of one-sample Reset pulses and short gate attacks between ticks.
- Identical final software feedback pixels for a 120-tick uninterrupted run and
  the same captured inputs processed after a presentation stall.
- Pause holding the image/frame index, and a fresh epoch reproducing the same
  software image from the same input sequence.
- Explicit overflow failure and recovery through a new transport epoch.
- Continued live probe replies with the readback-timing notice.
- Scalar bounds, Return/base behavior, and the unchanged 64-byte uniform size.

These checks establish the scheduling and software-state guarantees for the same
input sequence and implementation. They are not evidence of bit-identical GPU
pixels across devices, drivers, shader compilers, platforms, or builds. The live
GPU feedback route, external inputs, mid-performance edits, and seek-without-replay
limitations above still apply.

## Multipass feedback (wgpu)

Open **Scene (F6) → Multipass feedback**, select **Enable multipass buses** and
choose **Apply and clear history**. Keep the initial routing to try a delayed
Chladni field. Raise Feedback gradually to extend the trails. You can hear the changes if
the optical reader is active. Applying changes rebuilds the targets and
starts their history at black. Do this before a performance.

| Bus | Initial pass | Input | Delay in visual ticks |
| --- | --- | --- | --- |
| A | Scene | A | 1 |
| B | Echo | A | 0 |
| C | Chladni | B | 0 |
| D | Echo | C | 2 |

A graph has 1 to 16 buses, lettered A to P. **Add bus** appends a bus that
copies the one before it this tick; **Remove** takes the last bus away with
its settings. A route that still reads a removed bus is named in red until
you point it elsewhere. Projects saved with four buses open with four.

Every tick renders the buses in order, A first. Zero delay reads a bus already
rendered in this tick. Any bus can read any other bus or itself with a
delay from 1 to 16 ticks, subject to the memory limit. At 60 Hz in
Composition, 6 ticks is 100 ms. Free mode counts actual simulation steps.
Reset clears every history. The project stores the applied settings
in the optional instruments.visual_graph field. History pixels are transient.

**Scene** uses the current Scene shader, including custom WGSL and hot
reload. All Scene passes share that shader. The existing group 0 binding 1
receives the routed image. Choose the same bus with delay 1 for ordinary
feedback. **Mobius**, **Chladni** and **Aquifer** select fixed built-ins.
Chladni's **Sway** (0–200%, default 100%) scales its automatic rotation: the
rock with the beat, the turn with the Byte high nibble and the swirl of its
trail. At 0% the plate holds still except for the Roll lane, which suits
audiences prone to motion sickness.
**Copy** passes texels through. **Echo** mixes the input with the bus's own
previous output using the existing Feedback control as the history weight.
For example, to let a tracker ramp change the decay, set D to Echo and
sequence the visual Feedback lane. Routing itself is edited in Scene.

**Display and scan** selects one bus for the preview, optical reader and
shader probe. Internal targets can use RGBA16F to retain values between
passes or RGBA8 to reduce memory. The final conversion to RGBA8 clamps
values outside the display range. Choose 640×360, 960×540, 1280×720 or
1920×1080. Each bus keeps its own history: one target more than the
longest delay anything reads from it, sometimes a little more so the
rings stay in step. A single long Echo therefore costs memory on the bus it
taps, not on every bus. Most buses keep two targets, so 16 half-float buses
fit at 1280×720 but not at 1920×1080.
The 256 MiB estimate covers these targets and two display textures.
Driver overhead, readback buffers and briefly overlapping old and new
allocations during Apply are additional.

![Eight buses on the Cistern Square patch](media/visual-buses.png)

These are the eight buses of one graph, each displayed in turn in a movie
export of the Cistern Square patch:

- A: the Chladni plate.
- B: the Metaballs source.
- C: **Flow** of B.
- D: **Smear** of A along C.
- E: **Lookup** of D through an Ice table.
- F: **Remap** of E by B at 25%.
- G: **Echo** of F.
- H: **Matte**, laying G over A from eight ticks back where B is light.

Only A keeps a deep history, so at 1280×720 in RGBA16F the graph needs
169 MiB. With every bus as deep as A it would need 513 MiB and would not fit.

Disable the graph and apply to return to the original single-pass 640×360
renderer. Projects without graph settings use that path automatically.
The CPU fallback retains saved settings and runs its existing simulation.

To check the GPU path on a machine with an adapter, run
`cargo test -p leviathan-app --lib gpu_view:: -- --ignored --test-threads=1`.

## Procedural sources

In **Scene → Multipass feedback**, enable multipass buses. Open the effect menu
for A and scroll to **Sources**. Choose a source, select A under **Display
and scan**, then click **Apply and clear history**. To add trails, set B to
Echo, read A with zero delay, select B for display and raise Feedback.

![Twelve procedural sources at tick zero, rendered from the graph](media/visual-sources.png)

These are 256×144 captures of the initial source settings before downstream
passes, with the visual controls at zero. Each source generates its own
image. Its previous input and delay remain available when switching back
to a processor. The inactive route costs no extra history slots.

| Menu choice | Image | Controls specific to the image |
| --- | --- | --- |
| Oscillator | Three phase-offset sine waves | Density sets cycles per viewport height |
| Grid, Rings | Moving lattice or concentric waves | Density sets spacing |
| Noise, Fbm | Smooth value noise or five rotated octaves | Density and Seed |
| Voronoi | Moving sites with illuminated cell boundaries | Density and Seed |
| Circle, Box, Polygon | Outlined signed-distance fields | Polygon has 3–32 sides |
| Metaballs | Eight moving discs joined by a smooth minimum | Seed sets their starting positions |
| Harmonograph | Two damped pendulums on each axis | Ratio changes the faster pair |
| PixelOsc | Two-tone oscillators on an integer pixel grid | Geometry, Density, Cell, Spread, Threshold and a seed for Random |

**Per-bus settings** are saved on Apply. Scale changes magnification. Rate
sets signed clock speed, with 100% advancing one time unit per 60 simulation
ticks. Negative values reverse motion. Zero freezes the source clock while
tracker modulation remains active. Phase sets the starting time offset in
degrees of one clock cycle. Each bus keeps one set of generator settings
across source selections.

**Live modulation** uses the existing visual lanes. Zoom doubles the scale
at its maximum. Roll rotates the field. Field M shifts phase by one tenth
of a cycle per volt. Red pulse, Grid X and Blue accent lift the red, green
and blue channels respectively. Rotation and scaling on PixelOsc affect
the sampled field while the pixel grid stays aligned to the viewport.
Source time follows the visual frame index, so a fresh Composition epoch
repeats the initial pattern with the same settings and inputs.

**A two-tone study** — Try PixelOsc on A at 640×360 with Cell 6 px,
Saddle geometry, Density 19, Rate 4%, Spread 140% and Threshold 0%.
Sequence a slow Field M ramp from 0 to 2 V. Switch the geometry to Random
and vary Seed to replace the regular saddle with a distinct frequency
offset for each cell. Leave Echo bypassed for crisp binary edges.

## Media

A **Media** bus shows an image or a movie file, like TouchDesigner's Movie
File In TOP or Jitter's `jit.movie`. Choose **Media** in the Sources group
of the effect menu, then type or paste a path and press **Open**. You can
also drop a file on the bus's settings. When the graph has only one Media
bus, you can drop it anywhere on the window. The
[design note](MEDIA_INPUT.md) explains the choices.

![A movie on Media buses, slit-scanned, keyed and driving a smear](media/visual-movie.png)

These frames come from movie exports of the Cistern Square patch. The movie
is eight seconds of FFmpeg's `mandelbrot` source zooming in, 640×360 at
24 fps:

- C plays it with Ping-pong; it's shown at 1 and 4 seconds.
- D fills the frame at 250%.
- E slit-scans C over two seconds, so the right side shows older, wider
  frames.
- In F, the movie's magenta is chroma-keyed out over the Chladni plate.
- In H, Smear drags the plate along D's motion.

![A still on Media buses, keyed and smeared](media/visual-media.png)

The same patch with a 1024×1024 still from the `mandelbrot` source.

| Setting | Effect |
| --- | --- |
| File | The image or movie shown. FFmpeg reads stills such as PNG, JPEG, TIFF, WebP and BMP, animated GIFs, and movies such as MP4, MOV, MKV and WebM, up to 8,192 pixels a side. The panel shows the size, and for a movie its frame rate and length. **Clear** shows nothing. When the project lists more than one file, a menu picks between them. A numbered image can also play its whole run as a movie: see [Image sequences](#image-sequences). |
| Rate | Image sequences. The frames per second the images play at: 12, 15, 23.976, 24, 25, 29.97, 30, 50, 59.94 or 60. It belongs to the file, so every bus showing the sequence plays at it. |
| Fit | **Fit** shows the whole picture with transparent bars. **Fill** covers the frame and crops the overhang. **Stretch** fills the frame and ignores the picture's shape. **Original** centres it, one picture pixel to each graph pixel. |
| Keep alpha, Opaque | Keep the file's transparency (PNG, GIF, ProRes 4444, VP9 with alpha), or show it as opaque. |
| Resolution | Movies. The decoded size against the shown size: **Full**, **Half** or **Quarter**. Half holds four times the frames in the same memory, Quarter sixteen. |
| Compact | Movies. Keeps frames as YUV 4:2:0, as most video files do: 1.5 bytes a pixel instead of 4, so about 2.7 times the frames fit. Colour detail is kept at half the decoded size, and the picture is opaque. See [Compact storage](#compact-storage). |
| Stream | Movies. Reads the movie from disk two seconds at a time as it plays, instead of holding all of In–Out, so any length fits. See [Streaming](#streaming). |
| In, Out | Movies. The first and last frames used. Only this part is decoded and kept. |
| Position | Movies. **Song clock** plays the movie at Speed from Start. A visual parameter instead places the frame: 0 shows In, and full shows Out. |
| Glide | Movies placed by a lane. The fastest the frame may chase the lane, as a playing speed from 0% to 1,600%; 400% by default. A jumping lane, such as a gate, then scrubs through the footage instead of cutting. 0% jumps straight to the frame, which cuts and can flash. |
| Speed | Movies on the song clock. −400% to 400%. 100% plays at the movie's own rate, 0% holds the Start frame, and negative values play backwards. |
| Start | Movies on the song clock. The frame shown at the song's start, counted from In. |
| Ends | Movies on the song clock. **Loop** goes from Out back to In. **Hold** plays once and keeps the last frame, or the first when playing backwards. **Ping-pong** plays back and forth. |
| Memory | The memory this bus's frames take, the total for all media, and the limit they share. The limit is 1,024 MiB by default and is saved with the project. |

**Timing.** On the song clock, a movie follows the visual clock: the 60 Hz
tick that shaders see as `frame_index`, counted from the song's sample
position. At tick t, a bus
shows frame Start + ⌊t × Speed × rate ÷ 60⌋ of its In–Out part, then Ends
wraps or holds it. The sum uses whole numbers on the file's own frame rate,
so 23.976 fps stays exact over a long song.

- Seeking the song seeks the movie. An export shows the same frame at the
  same moment as a performance.
- 24 fps footage holds each frame for three ticks, then two: the 3:2 cadence
  of telecine. Frames aren't blended.
- In Composition, Reset clears feedback but doesn't restart a movie, because
  the tick comes from the song. In Free mode the clock counts rendered steps,
  and Reset restarts it, as it does for shaders.
- Footage with a variable frame rate, such as phone video, is resampled to its
  average rate, so frame numbers stay times.

**Scrubbing from a lane.** With a visual parameter as Position, the score
moves through the movie. A slow lane, such as Zoom or a pitch, scrubs it
smoothly. A gate's pulse dives into the footage on each hit and drifts back
as it decays.

- **Glide.** The frame moves at most Glide's speed each tick, so a jump of
  the lane becomes a fast scrub rather than a cut. The first tick after
  Apply, and every export's first frame, go straight to the lane's frame.
- **Repeatable renders.** The position is kept in whole fractions of a frame,
  so a render repeats exactly.
- **What it reads.** It reads the same values shaders see, after morphs and
  score overlays.

![A movie placed by the Grid Y gate lane, gliding back out as the gate decays](media/visual-movie-lane.png)

The zoom movie on Cistern Square, placed by Grid Y with the default glide.
The gate starts high, showing a deep frame. The movie then scrubs back out
to the wide view as the gate decays. Every lane's render passes the flash
check. With Glide at 0%, the Grid Y and Byte pattern lanes fail it, because
each jump cuts across the whole zoom.

**Decoding.** Media needs FFmpeg on the PATH, as movie export does.

- **Once, into memory.** Each clip's In–Out part is decoded once, on a
  background thread, at the size it's shown after Resolution, and never
  larger than the file. Then any frame is ready at once, so reverse,
  ping-pong and seeking cost nothing.
- **Loading.** A progress bar shows the load, and the bus is transparent
  until it's ready. A movie's decode seeks to a second before In instead of
  reading from the start, so a late In on a long file loads quickly. The
  frames are the same either way.
- **Sharing.** Buses that show the same part of the same file at the same
  size share one decode. Applying the graph again doesn't decode again
  unless In, Out, Resolution, Compact or the shown size changed.
- **Picture.** Phone footage is turned upright, and non-square pixels are
  shown at their proper shape. Colour uses the file's own matrix and range,
  or BT.709 for untagged HD and BT.601 below it.

**Memory.** Media that doesn't fit the limit can't be applied, so nothing is
decoded. The graph panel gives the total and the bus that takes the most.
Lower that bus's Resolution, turn on Compact or Stream, shorten its In–Out,
or raise the limit. At 24 fps, 1 GiB holds:

| 1280×720 | Full colour | Compact |
| --- | --- | --- |
| Full | about 290 frames (12 s) | about 776 (32 s) |
| Half | about 1,160 (48 s) | about 3,106 (2 min 9 s) |

Each Media bus's current frame also counts toward the graph's 256 MiB on the
GPU, with the planes it's unpacked from when Compact is on.

### Streaming

**Stream** plays a movie of any length. The bus reads two seconds of frames at
a time and keeps only two blocks in memory: the one it shows, and the one it
will need next.

- **Which block is next.** The next block comes from the same timing as
  playback, so a loop loads its start before it wraps, and Ping-pong loads the
  way back before it turns. A lane loads the block in the direction it's
  moving.
- **Exact frames.** Each block is decoded like any other part of the movie,
  seeking just before it. A streamed frame is the same, byte for byte, as the
  frame a bus holding all of In–Out shows.
- **Live.** If the next block isn't ready, the bus keeps showing its last
  frame until it is. This can happen after a jump, a fast scrub or a high
  Speed on a large movie. It never shows a wrong frame.
- **Exports.** An export waits for each block, so a streamed render is
  identical to one held in memory.
- **Memory.** The limit counts four seconds of frames for each streamed bus,
  whatever the movie's length: about 354 MB at 1280×720, or 133 MB with
  Compact. Two buses streaming the same file each count their own blocks.

![Two minutes of 1280×720 test pattern, streamed from 60 seconds in, at 400% and backwards](media/visual-stream.png)

The demo uses two minutes of FFmpeg's `testsrc` at 1280×720, 2,880 frames,
on Cistern Square. Held in memory, the whole clip would need about 10 GiB.
Even from In at 60 seconds it needs 4.9 GiB, so without Stream the project
is refused. The counter shows the second of footage on screen:

- **A** streams from In at 60 seconds, and reads 61, 65 and 69 at 1, 5 and
  9 seconds.
- **B** streams at Speed 400%, crossing a block every half second, and reads
  4, 20 and 36.
- **C** streams backwards from 100 seconds, and reads 99, 95 and 91.

The eight-second zoom rendered held and rendered streamed gives identical
frames. All five renders pass the flash check.

### Compact storage

**Compact** keeps a movie's frames as YUV 4:2:0, the way most video files
store them: full-size brightness, and colour at half the width and height.

- **How it works.** FFmpeg writes the frames in the file's own matrix at
  full range. When the shown frame changes, the GPU turns it back into RGB,
  so the rest of the graph sees the same picture as before.
- **What it changes.** Footage that is already 4:2:0 and shown at its own
  size looks almost the same, because its colour was already at half size.
  Decoded smaller than the file, or from an RGB source such as a PNG
  sequence, fine coloured detail softens. Greys come back exactly. The
  picture is always opaque, so leave it off for footage with transparency.

![The zoom movie with full colour and Compact, and their difference times eight](media/visual-compact.png)

The zoom movie on Cistern Square, filling the frame with Ping-pong:

- **A** keeps full colour.
- **B** turns on Compact.
- **The third column** is their difference, eight times brighter. It sits
  along the set's fine coloured edge, and the flat areas match.

Over all 640 rendered frames the median difference is 1 level in 255, and
the mean 1.8. Both renders pass the flash check.

**Files.** The project keeps a list of the files its Media buses show, with
each file's size, frame rate and length. A file inside the project's folder
is saved relative to it, so you can move or share the folder with its media.
Other files keep their full path. Applying the graph forgets files no bus
shows.

**Missing files.** A missing or unreadable file never stops a project
opening. Its bus stays transparent, and its settings show the problem. MP4
and release-folder exports refuse to start and name the file, so a render
can't silently lose footage. They also wait for every clip to load before
the first frame, so a render repeats exactly.

**Safety.** Media opens only regular local files. Project files are shared,
so FFmpeg is restricted to plain files: no network addresses, devices or
pipes. It runs without a shell, with 5 seconds to read a file's details and
10 minutes to decode it. Movie soundtracks aren't played; bring sound in
through the sampler. Footage can hold flashes and hard cuts that no setting
here removes, so check exports that use it. Android has no FFmpeg, so Media
buses there stay transparent.

### Image sequences

A folder of numbered images, such as `take_0001.png` to `take_0240.png`
from a render or a stop-motion shoot, plays as a movie. Open or drop any one
of them. If it's part of a run, the panel offers **Play the N numbered images
as a movie**. That plays the whole run from its first image at 24 fps, and
**Rate** changes the speed. From then on it is a movie: In, Out, Speed,
Start, Ends, Position and Resolution work the same, and each image is one
frame.

- **Numbering.** The number is the last run of digits in the name, so
  `shot_v2_0001_final.exr` counts by its `0001`. Padded and unpadded numbers
  both work, from any start. A run ends at the first gap or at an image with
  another extension.
- **Rendering into the folder.** **Rescan folder** counts the images again,
  for a folder still being written to. Opening an image again also counts
  them again.
- **Saved.** The project saves the first image, the count and the rate. A
  sequence inside the project's folder moves with it, as other media do. If
  images go missing, the sequence stops at the first gap.
- **Names that look like patterns.** A still whose name contains `%` or
  `[`, such as `frame%d.png` or `100%.png`, is read as the one file it is.

![The Life sequence at 12 fps, double speed, half speed ping-pong, and placed by Grid Y](media/visual-sequence.png)

The demo is ninety-six numbered PNGs of FFmpeg's `life` source on Cistern
Square, at 2.5 seconds:

- **A** plays them at 12 fps.
- **B** plays them at Speed 200%.
- **C** plays them at 50% with Ping-pong.
- **D** is placed by the Grid Y lane, which is near zero here, so it shows
  the first image.

All four renders pass the flash check. Rendered frames match their source
images: A shows image 30 at 2.5 s, and B shows image 72 at 7 s, after
wrapping.

### Smear a still along motion

| Bus | Pass | Main input | Settings |
| --- | --- | --- | --- |
| A | Metaballs | — | — |
| B | Media | — | An image, Fill |
| C | Flow | A, delay 0 | — |
| D | Smear | B, delay 0 | Flow from C; Everywhere; Persistence 96%; Spread 6 |

Display D. The picture is dragged wherever the blobs move, then heals back
to the still.

### Drag a plate along filmed motion

| Bus | Pass | Main input | Settings |
| --- | --- | --- | --- |
| A | Chladni | — | — |
| B | Media | — | A movie, Fill |
| C | Flow | B, delay 0 | — |
| D | Smear | A, delay 0 | Flow from C; Everywhere; Persistence 96%; Spread 6 |

Display D. The plate is dragged wherever the footage moves.

## Audio passes

Audio passes draw the sound itself, like TouchDesigner's CHOP to TOP or
Jitter's `jit.catch~`. Open the effect menu and scroll to **Audio**. They
read the master output, analysed on the audio clock, so a movie export draws
exactly what was heard. Mono pictures are white and stereo uses warm for left
and cool for right, so colour them with Process or route them as a matte or
displacement map.

| Menu choice | Picture | Controls |
| --- | --- | --- |
| Spectrum | Level across frequency, low on the left | Fill, Line or Bars; Mirror; Peaks; Rise; Low and High; Floor and Ceiling |
| Spectrogram | The spectrum's recent history, newest at the bottom | Length, 16 to 256 frames (240, four seconds, by default); Low and High; Floor and Ceiling |
| Scope | The waveform, held still by triggering on a rising zero crossing | Gain; Thickness |
| Vectorscope | Stereo image: Mid/Side stands mono upright; Left/Right is a Lissajous figure | Gain; Thickness |

**Channel** picks Mid (the default), Left, Right or Stereo. Stereo draws left
above the centre and right below it. **Floor** and **Ceiling** set the level
range shown, from −72 dB to −6 dB by default. **Low** and **High** set the
frequency range, at least an octave apart. Levels rise in about 10 ms and fall
over about 250 ms, and the peak line falls at 20 dB a second.

Some ideas to start from:
- **A displacement map.** Route a mirrored Spectrum into Process as the
  auxiliary input with Displace. The picture shifts one way inside the
  spectrum's outline and the other way outside it, so it tears along the
  shape of the sound.
- **Shape-reactive feedback.** Scope on A and Echo on B, reading A with Feedback
  raised, draws the classic oscilloscope trail.
- **A stereo mandala.** A Vectorscope through Process with the Kaleidoscope
  transform folds the stereo image into a mandala that widens as the mix does.
- **A spectral matte.** Spectrogram as a luma Matte reveals another picture
  wherever the sound has been.

**Rise** sets how many frames a Spectrum level takes to climb the full
height; levels fall as the analyser does. The default, 10 frames, keeps a
full-band entrance under the flash limit for a frame-filling Fill. Lower values
follow transients more tightly. 0 shows the analyser exactly, which can flash
on every entrance. A large bright fill still pulses with the beat, so keep it
below a quarter of the frame, or use Line or Bars, and check exports before
publishing.

Custom shaders can read the same data from `@group(1) @binding(2)`; see
[audio shader analysis](AUDIO_SHADER_ANALYSIS.md#spectrum-trace-and-spectrogram-audio_spectra).

## Two-input processing

Under **Scene → Multipass feedback**, choose **Process** on a bus. This runs
a coordinate transform, image modulation, colour adjustment and composite
in a single draw. Each section can be Off. Chain Process buses to use
several transforms or change the order. Click **Apply and clear history**
after editing. Save the project to keep the applied patch.

![Leviathan processing examples using Fbm and Rings](media/visual-processing.png)

### Build the combined example

| Bus | Pass | Main input | Aux input |
| --- | --- | --- | --- |
| A | Fbm | — | — |
| B | Rings | — | — |
| C | Process | A, delay 0 | B, delay 0 |
| D | Echo | C, delay 0 | — |

Select C for **Display and scan**. Use the default source settings. On C
choose Twist at 25%, Displace at 25%, Dither with 4 levels and Screen
at 50% mix. Leave both lane selectors on Constant. The last tile above
shows this combination at tick zero, rendered at 256×144 with neutral
visual uniforms. The other tiles show individual operations on A,
with B as the auxiliary image where needed.

For live control, change **Drive** to Field N and sequence a ramp from
−5 V to +5 V. The twist and displacement now reverse direction together.
Set **Mix lane** to Zoom and ramp it from 0 to 1 to bring in the rings.
Zoom will also magnify the source fields. Select D to add trails with the
Feedback lane. To hear the processed output, use the existing optical return.

### Signal order

1. **Transform** changes the primary sampling coordinates. Rotate uses
   half a turn at 100%. Scale spans ¼× to 4×. Scroll uses viewport
   fractions. Count sets repeats, mirror tiles, kaleidoscope sectors,
   ripple or wobble frequency, or pixel block width. Wobble follows beat.
2. **Modulate** reads the auxiliary image at the original screen position.
   Displace uses red and green, centred on 0.5. Other modes use luminance.
   Hue modulates the primary colour after sampling. The main input uses
   mirrored edges and linear filtering. Count is shared with Transform.
3. **Colour** processes that sample. Tone controls signed effects. Threshold
   and LumaKey map −100% to black and +100% to white. LumaKey changes
   alpha, so use Over to see the other layer behind it. Levels controls
   Posterize, Dither, Contours and SineFold.
4. **Composite** combines the processed primary with the same auxiliary
   image. Over puts the primary in front. Under puts the auxiliary in
   front. Both use straight alpha. A [Mesh with Cutout](mesh.md#cut-a-model-out-of-its-background)
   or a [Matte](#matte) in Cutout mode supplies that alpha. Mask scales RGB by
   auxiliary luminance. AlphaMask multiplies the two alpha channels, keeping
   the primary where the auxiliary is opaque. Remove does the opposite: it
   keeps the primary where the auxiliary is transparent, like p5.js REMOVE.
   Mix interpolates from the processed primary to the result. For Wipe and
   LumaWipe it sets progress.

   The colour blends follow p5.js and the W3C canvas definitions, with the
   primary as the backdrop and the auxiliary as the source:

   | Leviathan | p5.js | Result |
   | --- | --- | --- |
   | Blend | REPLACE (at 100% Mix) | The auxiliary |
   | Add, Subtract | ADD, SUBTRACT | Sum or difference, unclamped on half-float buses |
   | Multiply, Screen | MULTIPLY, SCREEN | Darken or lighten by the other image |
   | Lighten, Darken | LIGHTEST, DARKEST | Per-channel maximum or minimum |
   | Difference, Exclusion | DIFFERENCE, EXCLUSION | Exclusion is the softer, lower-contrast difference |
   | Overlay, HardLight | OVERLAY, HARD_LIGHT | Multiply or screen, chosen by the primary or the auxiliary |
   | SoftLight | SOFT_LIGHT | A gentle HardLight |
   | Dodge, Burn | DODGE, BURN | Brighten or darken the primary by the auxiliary |

   SoftLight, Dodge and Burn read both inputs clamped to 0–1. **Aux alpha**,
   shown for the colour blends, weights each blend by the auxiliary's alpha,
   so its transparent pixels leave the primary untouched. Use it with a
   cutout auxiliary. New processors turn it on. Processors saved before it
   existed load with it off, so their projects look the same.

Drive multiplies Amount, Depth and Tone. Mix lane multiplies Mix and clamps
the result to 0–100%. Constant supplies 1. Roll and Field M/N are bipolar,
Byte maps 0–255 to 0–1, and other lanes use their existing normalized values.
Use separate buses for independent control of two parameters. An effect
with only Count or Levels ignores Drive.

The auxiliary selector appears when modulation or compositing is active.
The two inputs can tap different ticks of the same bus. A zero-delay tap
must read an earlier bus. Both delays contribute to the longest active
history, so choosing a long delay may require reducing resolution. Turning
off both auxiliary operations releases that delay requirement. Existing
projects default to no processing.

## Matte

**Matte** cuts its main input out along a matte and lays it over a
background, like TouchDesigner's Matte TOP. With the Chroma channel it is
also a chroma keyer, like the Chroma Key TOP or Jitter's `jit.chromakey`.
Choose it on a bus, and choose the foreground with that bus's own input
selector.

| Setting | Effect |
| --- | --- |
| Output | **Composite** lays the foreground over the background where the matte is white. **Cutout** keeps only the foreground, with the matte as its alpha, for a later Over, Under or AlphaMask. **Matte** shows the matte in grey, for checking the edge. |
| Background | The bus and delay laid behind the foreground. Hidden when the output doesn't use it. |
| Matte from | **Main** (the foreground), **Background** or **Bus**, which adds a third input with its own delay. |
| Channel | Alpha (the default), Luma, Red, Green, Blue or **Chroma**: how far each colour lies from the key colour. |
| Key, Spill | For Chroma: the colour keyed out, with **Green** and **Blue** screen presets and a colour picker, and how much of its tint to take out of what is kept. |
| Invert | Swaps what is kept and what is cut. |
| Threshold, Softness | Where in the channel's range the edge sits, and how wide a range it ramps across. 50% and 100% use the channel as it is. Softness 0 is a hard key. |
| Choke | Moves the edge inwards by up to 16 pixels. Negative values spread it outwards. |
| Feather | Softens the edge this many pixels to each side, up to 16. |

The defaults (Composite, Alpha, 50%, 100%, no choke or feather) pass an
opaque foreground through unchanged, so start by choosing a channel.
Feather alone blurs the keyed matte over a disc. Choke re-keys that blur
at a shifted level, as After Effects' Matte Choker does, so it also rounds
corners. A positive choke removes details narrower than twice the choke,
and a negative one fills holes that narrow. A 1-pixel feather smooths the
stepped edge of a hard key.

### Chroma key

The Chroma channel is 0 at the key colour and 1 at grey, white or black,
so the matte cuts where colours are close to the key. It compares hue and
saturation in OKLab, relative to lightness, so a screen in shadow keys
like the lit screen: the key green at a quarter of the light is still
0.003 from the key. Below a lightness of 5%, colour fades out of the
comparison, so near-black hair and costume stay foreground.

![Chroma keys on the Cistern Square patch](media/visual-chroma.png)

In the top row, a Lookup paints the Metaballs (B) onto chroma green, and a
Matte keys that green out over the Chladni plate (A). In the bottom row the
key is the Metaballs' own teal fill, `[4, 60, 70]`. One key takes all of
its shading, and Invert keeps only the teal.

| Bus | Pass | Main input | Settings |
| --- | --- | --- | --- |
| A | Chladni | A, delay 1 | — |
| B | Metaballs | — | — |
| C | Lookup | B, delay 0 | Gradient: chroma green to 25%, then warm colours |
| D | Matte | C, delay 0 | Background A, delay 0; Chroma, Green; Threshold 30%, Softness 25% |

Start from the Matte output and move Threshold until the screen is black and
the subject white, then widen Softness for the edge. Threshold 30–40% with
Softness 20–30% suits an evenly lit screen. Colours near the key's hue,
such as a leaf in front of a green screen, key out with it.

**Spill** removes the part of each kept colour that leans toward the key's
hue, at up to 100%. That clears the green fringe where a subject blends
into the screen, and green light reflected onto it. Colours leaning away
from the key, such as skin tones in front of green, are left alone. Yellows
and greens lose saturation, because they share the key's direction.

### Key a sculpture's silhouette over a plate

| Bus | Pass | Main input | Other inputs |
| --- | --- | --- | --- |
| A | Chladni | A, delay 1 | — |
| B | Mesh, Cutout on | A, delay 0 | — |
| C | Matte | B, delay 0 | Background A, delay 0 |

Display C. With Alpha as the channel, the sculpture covers the plate.
Choke 1 with Feather 2 trims the stepped rim that Over would show. Set
Output to Matte to see the edge while adjusting it. The matte also scales the
foreground's own alpha, so a negative Choke widens a key over an opaque
foreground but cannot reach past a cutout's edge.

Every input of a Matte bus follows the usual routing rules. A zero-delay
input must read an earlier bus, and every delay counts toward the history
limit.

## Optical flow and smear

**Flow** measures how its input moved since the previous frame, like
TouchDesigner's Optical Flow TOP. **Smear** carries its own previous output
along that motion while the input refreshes it. Together they make the
flow-feedback smear and datamosh looks. Both are under **Motion and time** in
the effect menu. For a ready-made setup, open **Examples → Optical-flow smear**.
It puts Flow on B and Smear on C, both reading A, and displays C, leaving A
and D as they were.

![Flow and Smear on Metaballs and a Chladni plate](media/visual-flow.png)

These are frames from movie exports of the Cistern Square patch, with the
Metaballs source on B, Flow measuring B on C, and Smear or Process on D. In
the bottom row, the smears and the displacement act on the Chladni plate
from A, driven by the blobs' motion. The last tile is Flow measuring the
plate itself.

### Flow

Flow reads its input and that input's previous frame, so its delay can be at
most 15.

| Setting | Effect |
| --- | --- |
| Show | **Vectors** (the default) encode motion for Smear and Process Displace: red is rightward and green downward, around mid-grey, and blue is speed, so a still picture reads olive. **Colour** shows direction as hue and speed as brightness. Every hue has the same lightness (OKLab), so noisy flow that flips direction doesn't flicker. **Speed** is a grey motion matte. |
| Levels | How large a motion it follows: about 2, 4, 8 or 16 pixels a frame for 1 to 4 levels. Each level costs more. |
| Threshold | Ignores motion slower than this, from 0 to 5 pixels a frame (0.2 by default), to quieten noise and shimmer. |
| Smoothing | Keeps this much of the last frame's result, to steady the field. |
| Range | For Colour and Speed: the speed shown at full brightness, in percent of the frame height a frame. |

It is Lucas–Kanade optical flow, refined from coarse to fine. Each level
compares a 5×5 grid of points spaced 8, 4, 2 or 1 pixels apart, after
warping the previous frame by the motion found so far. Flat, featureless
areas report no motion, so a plain shape moves at its edges. Where warping
the previous frame doesn't explain the change, the change isn't treated as
motion and Flow reports none. That covers something appearing, a cut, a
fade, shimmer, or the empty frame after **Apply and clear history**. Flow is the most expensive pass: at three levels it
reads about 400 texels per pixel. At 1920×1080, use fewer levels if frames
arrive late.

Vectors are 0.5 + 4 × motion, measured in frame heights per frame. Process
**Displace** reads them directly, and at 25% depth it moves a picture by
exactly the measured motion. On an RGBA8 graph, motion beyond an eighth of
the frame height per frame clips; RGBA16F does not.

### Smear

Smear's main input is the picture that refreshes it. **Flow from** picks a
Flow bus showing Vectors.

| Setting | Effect |
| --- | --- |
| Amount | How far the past moves along the motion. 100% carries it exactly with the moving parts, more throws it ahead, and negative runs it backwards. |
| Persistence | How much of the carried past stays each frame (92% by default). The **Feedback lane** option scales it live. |
| Moving parts / Everywhere | With Moving parts, still areas show the input and only moving ones keep their past, so motion blooms. Everywhere keeps the past across the whole frame, like Echo. |
| Spread | Gathers motion from this many pixels around each point, weighted by speed, so the past streaks past moving edges into empty space. |
| Blocks | Moves the past in square blocks, like a broken video codec. |

At 100% with an accurate flow, the past simply travels with what moved. The
smear comes from disagreement: an Amount other than 100%, Spread reaching past
an edge, or a flow measured from a different picture.

**Datamosh.** Measure one source and smear another. Put a Chladni plate on A
and the Metaballs source on B. Put Flow on C reading B. Put Smear on D, reading
A, with Flow from C, Everywhere, 97% persistence, Spread 10 and 16-pixel
blocks. The plate is then dragged around by the blobs' motion. Raise
Persistence for a longer hold and lower it for a quicker return to the clean
picture.

**Motion matte.** Flow showing Speed, used as the Luma matte of a Matte pass,
reveals one picture wherever another moves.

Smear and datamosh images change only as fast as the motion that drives
them. Flow's Colour and Speed views are as steady as the motion they measure.
On busy, shimmering sources a very low Range can make patches pulse a few
times a second, so check exports before publishing.

## Lookup and remap

**Lookup** recolours its input through a table, like TouchDesigner's Lookup
TOP or Jitter's `jit.charmap`. **Remap** reads its input at coordinates taken
from another bus, like the Remap TOP or `jit.repos`. Both are in the first
group of the effect menu.

![Lookup and Remap on a Chladni plate and Metaballs](media/visual-lookup.png)

These are frames from movie exports of the Cistern Square patch, with the
Chladni plate on A and the Metaballs source on B. D is Lookup or Remap.

### Lookup

| Setting | Effect |
| --- | --- |
| Index | What picks the place on the table: **Luma** (the default), **Red**, **Green**, **Blue**, **Alpha**, or **Per channel**, where red, green and blue each look up their own channel of the table. |
| Table | **Gradient**: up to eight colour stops, with presets (Heat, Ice, Verdigris, Duotone, Grey, Invert and Cycle) and a preview strip. **Bus**: a row of another bus, chosen by Row, read from left to right. |
| Low, High | The input range spread across the table. |
| Steps | Bands the input into flat steps, like a posterise. |
| Offset | Shifts the input along the table. |
| Ends | Past the ends of the table: **Hold** the end colours, **Repeat** from the start, or **Mirror** back along it. |
| Cycle | Palette cycling: moves along the table up to 25% of its length a second. |
| Mix | How much of the looked-up colour covers the input. Alpha is kept. |

Gradients mix stop colours as they are displayed (sRGB), as p5's `lerpColor`
does. The **Cycle** preset keeps similar lightness all round and the same
colour at both ends, so cycling it doesn't show a seam.

Cycling is built so it can't flash:

- It goes round a table whose ends are the same colour, and there and back
  along any other, whatever Ends says. A black-to-white table never snaps
  from white to black.
- Steps band the input, not the table, so cycling moves each band's colour
  smoothly instead of making whole bands jump.
- Speed is capped at a quarter of the table a second. Even a table that
  alternates light and dark three times then changes any pixel less than
  twice a second.

Large flat areas change colour together, so a high-contrast table still
pulses gently. A narrow Low/High range acts like strong contrast: on a smooth
source it's fine, but on a noisy one (grain, a shimmering texture) it can turn
the noise into flicker.

### Remap

**Map bus** chooses the map and its delay; the main input is the picture moved.

| Setting | Effect |
| --- | --- |
| Red/green as x/y | Each pixel reads the picture where the map's red and green say: 0 to 1 across and down. A ramp with red rising across and green down is the identity. |
| Luma across, Luma down | The map's luma chooses the column (or row), and each pixel keeps its own row (or column), for slit-scan-like shears. |
| Amount | 0% leaves the picture alone, 100% reads exactly where the map says, and values between blend the two places. Low amounts turn any image into a gentle warp. |
| Edges | Where the map points outside the frame: **Mirror** (the default), **Repeat**, **Clamp** or **Transparent**. |
| Nearest | Moves whole pixels without blending them, for a hard pixel shuffle. |

Remap differs from Process **Displace**, which moves each pixel by an offset.
Remap reads from absolute places, so a map can scramble, mirror or fold the
picture anywhere.

## Light, lamps and materials

![Scales as stained glass, agate, lit bodies and lamps among scales](media/visual-light.png)

**Light** (under **Fields and 3D**) takes lamps from one bus and bodies from another
and works out the light: soft shadows, coloured bleed and light soaking into things.
**Examples → Lamps among scales** sets one up.

| Input | What it is |
| --- | --- |
| from | The lamps. Colour is the light's colour, brightness its strength. |
| Bodies | What is in the way. Brightness is how dense it is, hue the colour it passes on. |
| Ground | Optional: a picture that light falls on without being blocked, such as a stone slab. |

| Setting | Effect |
| --- | --- |
| Power, Exposure | Strength of the lamps, and brightness of the picture. |
| Density | 5 to 30 looks like jelly, petals or wax. Above 100 looks like stone. 0 leaves the bodies out. |
| Scatter | How much light a body passes on rather than absorbs. |
| Stain | 0% is milk: light spreads inside. 100% is stained glass: light goes straight through and is filtered. |
| Bounces | How often light may be passed on. Dense, pale bodies need more. |
| Haze, Air | How foggy open space is, and how visible the light in it is. |
| Relief, Shine | Shades brightness as height, from the side each colour of light comes from. |
| Sky, Sun | Light from outside the picture. The sun's angle points towards it, and its size softens shadows. |
| Show | The finished picture, or the bare light, to multiply with in Process or read as sound with the optical reader. |
| Detail | The size of the light grid: 128, 256 or 512 cells. Bodies are always drawn at full size. |

The cost depends on Detail and Bounces, never on how many lamps or bodies there are.
Nothing carries over between frames, so scrubbing and exports are exact. Light needs a
GPU with compute shaders.

Three sources are made for it, under **Sources**:

- **Lamps**: 3 to 32 drifting coloured lamps. Each brightens with a gate, lanes 1 to 4
  by default, by the amount **Pulse** sets.
- **Scales**: domed cells on a triangular lattice, with **Gaps** and **Colours**.
- **Agate**: banded stone, best as a ground.

Bright, fast gates with a high Pulse can flash. Check exports as for any piece.

## Veins

![A lit leaf, a thicket, a growing dish and a crown](media/visual-veins.png)

**Veins** (under **Sources**) grows a leaf, mycelium or branching crown in time with the
song. **Examples → Lit leaf** shows one with light running through it.

| Setting | Effect |
| --- | --- |
| Shape | **Leaf** has one root and a midrib. **Thicket** fills the picture, **Dish** a disc, and **Crown** rises from the bottom edge. |
| Roots | Up to eight. Growths from different roots stop where they meet. |
| Evenness, Midrib | Evenness 1 wanders wildly and 10 grows straight. A lower Midrib opens a leaf's side veins out. |
| Finest, Thickness | The thinnest vein drawn, and the width of them all. |
| Growth | **Held** at a percentage, **Once** from the start of the song, or in a **Cycle** that fades and starts again. |
| Signals | Light that runs out from the roots and glows at growing tips. **At once** is how many are on their way, **Every** how often one leaves. |
| Gates | How much signals wait for a gate. Roots take lanes 1 to 4 in turn. |
| Show | The picture, the **Glow** alone as lamps for a Light bus, or the **Body** as what they light. |

The veins are worked out once, when you press Apply. Growth and signals follow the
song's position, so scrubbing and exports are exact.

## Colonies

![Leaf skin, a drought, frogspawn and a reef after a heatwave](media/visual-colonies.png)

**Colony** (under **Sources**) draws cells that decide for themselves. About 160 times in
a life, every cell walks down a small tree of questions and does what it finds at the end.

| World | What happens |
| --- | --- |
| Skin | Leaf cells grow and divide, and some become pores. Drought closes the pores and kills. |
| Spawn | Frog eggs cleave, grow tails and hatch. Mould spreads by touch. |
| Reef | Coral tips reach for the light and fork. Heat bleaches them. Some recover, and algae take others. |

- **Life** runs once over a number of beats, in a cycle, back and forth, or is held at one
  moment. The whole life is worked out when you press Apply, so scrubbing is exact.
- **Drought**, **Mould** or **Heat** sets how bad the weather gets, and when. The usual
  rules react at about 50%.
- **Rules** shows the questions and lets you change, add and remove them.
- **Story** lists the first beat of each event type. In Cycle mode, events fill
  the first 94% of the cycle, matching the picture and the notes.
- **Show → Glow** and **Body** are the lamps and bodies for a Light bus.
- **Depth** sets how round and deep the cells look. 0% draws them flat, and so do colonies
  saved before this setting existed.

### Blend a colony with other layers

![Six colonies blended with other shaders](media/visual-colony-blends.png)

Three views are made for mixing. Use the same colony settings on each bus, and only change
**Show**.

| Show | What you get | Use it for |
| --- | --- | --- |
| Body | The cells alone, clear around them | The auxiliary input of a [Process](#two-input-processing) bus. With **Aux alpha** on, only the cells blend. |
| Depth | White is near, black is far | The matte bus of a [Matte](#matte), with **Luma**, to put a layer between near and far |
| Normals | Red is right, green up, blue towards you | The auxiliary input of **Displace**, so a pattern bends round the cells |

To put the song's spectrogram behind the front coral:

| Bus | Pass | Settings |
| --- | --- | --- |
| A | Colony | Reef, Picture |
| B | Colony | Reef, Depth |
| C | Spectrogram | |
| D | Process | A, with C at delay 0, Screen, Mix 85% |
| E | Matte | A over background D at delay 0. Matte from bus B at delay 0, Luma, Threshold 48%, Softness 12% |

Normals carry every little cup on the coral. **Blur** them before Displace for clear glass.

### Turn a life into notes

**Notes** turns a life into music. Choose what to listen for, such as births or hatchings,
then a lane and a scale, and press **Write into this pattern**. Every event becomes a note
on the row where the picture shows it, and cells higher up play higher notes. If at least
one event matches, the new notes replace the lane's notes in that pattern. Undo brings
them back. If nothing matches, the lane stays unchanged. The first occurrence of the
pattern in the song chain determines which part of the life it gets.

What is invented: every number. The rates are chosen so that a story fits into a tune.

## Iron pond

![Coils in dark water silting up with iron filings while threads grow between them](media/visual-iron-pond.png)

**Iron pond** (under **Sources**) is a tank whose state is a byte. In 1962 Stafford Beer
tried to compute with a pond: he fed iron to plankton and drove them with coils. It failed
because the iron settled as silt and swamped the coils. Here that failure plays the music.

- Plankton steer along the coils' field, eat dissolved iron and leave it behind as silt.
- Silt creeps to the coils. A coil that is **buried** turns on.
- A buried coil grows an iron **thread** to another coil. When it arrives, that coil turns
  on too.
- Once **Stir at** coils are on, the tank is **stirred**: the iron dissolves, the threads
  break and it starts again.

The eight coils are the byte's eight bits. Coil 1, just right of the top, is bit 0, and
the rest follow clockwise. **Story** lists every event with its beat and the new byte.

**Run**, **Over** and **Seed** work as they do for a colony. The run is worked out when you
apply it, so live playback and exports match.

**Show** picks what the bus holds:

| View | Use |
|---|---|
| Picture | The tank |
| Glow | Only what shines, as lamps for a **Light** bus |
| Silt | White where iron lies deepest: a matte or a height |
| Field | The direction of the field, for **Displace** |

### Play the pond

1. Open the pattern to write into, then press **Write into this pattern** under **Byte**.
   Every row's ByteBus is set to the coils' byte while that pattern plays. Undo works.
2. In Patch Studio, patch the tracker's ByteBus into a [Parametron Ring](parametron.md).
   Its tone then follows the silt: equal pairs of coils sound a harmonic and opposite pairs
   cancel it.
3. To strike only when something happens, turn on **Note on each change** before writing,
   and patch that lane's gate to **Quench**. This replaces the lane's notes.

Write each pattern of the song in turn. Each gets the stretch of the run it plays over, and
a pattern used more than once gets its first. [Iron pond](../examples/iron-pond.leviathan.json)
is already written: play the chain.

### Let the pond listen

By themselves the coils' currents swing slowly. Under **Listen**, notes drive them instead,
so silt gathers where the music is.

1. Choose **A coil for each lane**, or **One lane by pitch**. By pitch, each semitone up is
   the next coil clockwise, so an octave is the coil opposite and a fifth is the one next
   door. A drive fades by half every two beats.
2. Press **Listen to the song**, then **Apply and clear history**.
3. Write the byte into your patterns again.

A fifth often lands on both bits of a pair, which brings out one harmonic of a Parametron
Ring: A and E, C and F, D and G, B and F sharp. Strike the ring with the same tune and each
note sounds through the silt that earlier notes left.
[The pond listens](../examples/iron-pond-listens.leviathan.json) does this.

**Echo** lets the tank hear itself. Whenever the byte changes, the pairs of coils that sound
on a ring are pushed by the new chord, and that changes what is buried next.

The pond hears the notes as written, with their velocities, from the start of the song. It
doesn't hear audio, live playing, mutes, chance or fill conditions. Listen again after
changing the notes, **Run** or **Over**. **Forget** gives the currents back their own swing.

## Time machine and slit-scan

**Time machine** keeps the last frames of its input and shows each pixel
from its own moment, like TouchDesigner's Time Machine TOP or a Jitter
slit-scan patch. With **Position (slit-scan)**, a pixel's place in the frame
picks its moment: the newest is at one side and the oldest at the other, so
moving shapes stretch and bend across time. With **Map bus**, a channel of
another bus picks it: dark is now, light is the oldest frame. It is under
**Motion and time** in the effect menu.

![Time machine on Metaballs and a Chladni plate](media/visual-time.png)

These are frames from movie exports of the Cistern Square patch, with the
Chladni plate on A and the Metaballs source on B. Each tile adds one Time
machine reading A or B. In the last two, each bus picks the moments of the
other.

| Setting | Effect |
| --- | --- |
| Moment from | **Position (slit-scan)** (the default) or **Map bus**. |
| Newest at | For Position: **Left** (the default), **Right**, **Top**, **Bottom**, **Centre** (the past spreads outward in rings) or **Edges** (it closes inward). The oldest moment is on the opposite side. |
| Map | For Map bus: the bus and its delay, and the channel read: **Luma**, **Red**, **Green**, **Blue** or **Alpha**. **Invert** makes light the present. |
| Frames | How far back the oldest moment is: 2 to 240 frames (60 by default). Composition mode ticks at 60 Hz, so 60 frames is one second; Free mode stores one frame per rendered step. |
| Resolution | The size of the stored frames: **Full**, **Half** (the default) or **Quarter**. Half keeps a quarter of the memory, and the past is slightly softer. |
| Blend | Mixes the two nearest stored frames, so time is smooth rather than banded (on by default). |

The pass stores its input every tick, so the newest moment is the current
frame. The store starts empty whenever the graph is applied. Until it fills, the old
side shows the first frame stored rather than black. Stored frames keep 8
bits a channel, so values above white on an RGBA16F graph are clipped.

Stored frames count against the graph's 256 MiB along with its history. At
1280×720, 240 frames take 211 MiB at half size and 53 MiB at quarter size;
full size fits about 60 frames next to a small graph. Two or three Time
machines in one graph need Half or Quarter, or fewer frames.

A slit-scan changes only as fast as its input. A map moves each pixel
through time as fast as the map changes. A hard-edged or flickering map
makes pixels jump between moments up to four seconds apart, so prefer a
smooth map such as a soft field, and check exports before publishing.

## Texture and simulation

Open **Scene → Multipass feedback**, enable multipass buses and open a bus's
effect menu. The **Texture and simulation** section has 18 stages. Apply
edits before starting a take. Applying clears the histories on all buses.
The project keeps one set of texture settings per bus and rebuilds the
simulation from its seed on reset.

![Simulation fields and neighbourhood effects rendered in Leviathan](media/visual-textures.png)

These captures use the RGBA16F graph at 256×144. Gray–Scott has advanced
240 steps after seeding. Life and Brian’s Brain show their second generation.
The remaining examples process the first frame of Fbm.

### Grow a field from a tracker pattern

| Bus | Effect | Setup |
| --- | --- | --- |
| A | PixelOsc | Cell 6 px, Saddle, Density 19, Threshold 85%, Rate 4% |
| B | Gray–Scott | Read A at delay 0, Inject 12%, Inject lane RedPulse |
| C | Process | Read B at delay 0, colour Duotone |
| D | Tape | Read C at delay 0, Radius 2, Mix 30% |

Use RGBA16F and display B first. Leave **Seed from input** off. Program
short pulses on the visual Red pulse lane with long gaps. The bright cells
on A introduce reagent during each pulse. B keeps evolving in the gaps.
Select D and apply for the processed version. For an optical return, select
the bus you want to scan under **Display and scan**.

### Simulation timing and state

Each simulation reads the previous tick of its own bus. Its routed image
is a separate seed or injection signal. Enabling **Seed from input** takes
one luminance mask on the first tick after reset. Choose a source on an
earlier bus with delay 0 so that the mask has data on that tick. Positive
delays initially read cleared history. With input seeding off, **Seed**
controls the starting pattern. With Inject also at zero, no input is needed.

- **Gray–Scott** uses a nine-point diffusion stencil on a wrapping field.
  Feed and Kill are displayed multiplied by 10,000. The defaults 360 and
  620 mean 0.036 and 0.062. Red stores 1 − A, green stores B, and blue
  adds contrast. Inject blends masked pixels toward the starting reagent
  concentrations. RGBA8 quantizes each step and can change the pattern.
- **Life** uses Conway's eight-neighbour rule. **Brian’s Brain** fires a
  resting cell with exactly two firing neighbours and has one refractory
  generation. Both wrap at the edges. Inject is a per-tick probability of
  exciting eligible pixels above Threshold. The random draw uses position,
  Seed and the visual frame index. Replaying a take with probabilistic
  injection requires the same frame indices and inputs.
- A reset seeds the first frame, even at a nonzero song position. Each
  subsequent simulation tick advances one step. Composition gives 60
  ticks per second. Free mode advances on rendered steps.

### Filters and video

**Mix lane** scales the filter mix. **Inject lane** scales simulation
injection. Both clamp the selected visual control to 0–1. Constant applies
the full knob setting. Radius is a pixel offset for taps or distortion.
Filters clamp samples at image edges. The 3×3 kernels retain nine taps as
Radius increases, so stack blur passes for a smoother wide blur.

| Stages | Behaviour |
| --- | --- |
| Blur, Sharpen, Sobel edges, Emboss | Weighted Gaussian blur, unsharp filtering and two gradient treatments |
| Dilate, Erode | Per-channel neighbourhood maximum or minimum |
| Normal map, Refraction | Encode luminance gradients or use them to displace the input |
| Bloom, RGB split | Blur bright samples above Threshold or offset red and blue |
| Pixel sort | Sort contiguous runs at or above Threshold by luminance inside 2–16 pixel spans. Choose horizontal or vertical and ascending or descending. Dark pixels separate runs. The last partial span stays in bounds. |
| Chroma bleed, Ringing | Delay YIQ chroma or add a short luma echo |
| Tape | Combine chroma bleed, ringing, line jitter, rolling tracking error, head switching, noise and dropouts |
| CRT | Curve the image and apply a phosphor mask, scanlines and edge falloff |

Pixel sorting is local to each span. Larger spans increase per-pixel work.
Check the intended performance resolution before using it live.

## Fields and 3D

See [Mesh sources](mesh.md) for indexed models, lighting and the Rose Window project.

In **Scene → Multipass feedback**, select a bus and open **Fields and 3D**.
The ten choices below use that bus's saved field settings. Apply starts a
new history. Project files store the settings and seed. The running
particles and pigment are transient.

![Fields rendered on the Leviathan graph](media/visual-fields.png)

The sheet uses 320×180 RGBA16F with neutral tracker controls. Physarum
uses 4,096 agents. The two simulations show tick 125 and the other tiles
show tick 37. The last four images are ray-marched scenes.

### Steer a colony with a tracker lane

| Bus | Effect | Settings |
| --- | --- | --- |
| A | Quasicrystal | Order 7, Speed 25% |
| B | Physarum | Attraction 75%, Input lane GridY, read A at delay 0 |
| C | Marbling | Pigment 65%, Input lane RedPulse, read B at delay 0 |
| D | Process | Read C at delay 0, Screen with B as auxiliary at delay 0, Mix 35% |

Start at 640×360, RGBA16F. Display D. On the visual Grid Y lane alternate
between 0 and 1 over several bars. At zero the colony follows its own
trails. At one the brighter parts of A also attract agents. Pulse Red
pulse on the beats where the trail image should colour the ink. The
displayed bus also feeds optical scans and shader probes.

**Physarum** advances one population per bus, from 1,024 to 131,072
agents in steps of 1,024. Each agent compares a forward sensor and two
side sensors against the previous trail and optional input. Sensor sets
the distance in pixels, Spread the angle on each side and Turn the
steering increment. Positions wrap across the viewport. Speed 100%
moves one pixel per tick. The compute pass counts visits in an integer
buffer. The render pass diffuses and decays the old trail before adding
the deposits. Green stores trail strength. Zero speed stops translation
while agents continue to sense and deposit.

The display includes 16 bytes per agent and 4 bytes per pixel for each
colony in the 256 MiB graph budget. Physarum requires wgpu compute and
fragment storage buffers. The other field choices use fragment shaders.
If no image input is needed, keep Attraction or Pigment at zero to avoid
reserving history for that route. Reset clears the trail and initializes
the agents on the next tick. A fixed seed and repeated inputs enable
replay on the same adapter. Long runs can diverge across GPUs.

**Marbling** starts with bands of pigment, then warps the previous image
with a vortex and a comb. Order sets comb density. Roll changes comb
orientation. Drop every sets the interval in simulation ticks. Each drop
pushes existing pigment outward. Speed changes the flow independently of
the drop clock. Pigment blends the routed image into the initial bands,
the new drops and a small continuous feed. The drop schedule follows the
visual frame index, so restarting from the same tick matters.

### Mathematical fields and solids

Zoom, Roll and Field M control magnification, rotation and time offset
on these eight generators. Red pulse, Grid X and Blue accent increase
their respective colour channels. Speed 100% advances one time unit per
60 simulation steps.

| Choice | Construction |
| --- | --- |
| Quasicrystal | Seeded phases on a star of plane waves. Order sets the wave count. |
| Hyperbolic disc | A moving Poincaré disc tiling built from circular and radial reflections. Order sets the polygon order from 7 to 16. |
| Newton basins | Iteration for the cube roots of a rotating complex value. Colour follows the root and convergence time. |
| Interference | Radial waves from a moving ring of emitters. Order sets their count. |
| Linked rings | Two interlocked toruses with a changing relative angle |
| Gyroid | A periodic surface clipped to a sphere |
| Menger sponge | Three levels of box subtraction |
| Metaballs 3D | Six moving spheres joined by a smooth minimum |

The solids trace up to 80 steps per ray and estimate normals at the
surface. Check performance at the intended output resolution before a
live set, especially with several 3D buses running together.

## Visual Patch Studio

Open Visual patch or right-click the GPU display in Patch Studio. Select a bus in the wiring diagram to edit its source, processor and routing. With more than about eight buses the diagram scrolls sideways. Apply the draft to install the graph. Revert discards unapplied routing changes. Tracker edits take effect separately and participate in tracker undo.

For a timed reveal, prepare distinct images on A and B. Select A as output, Wipe to B and choose the same visual scalar in Progress and the row editor. Use Set at its minimum on the first row and Ramp to its maximum over four beats on a later row. Return releases the lock. Clear removes that cell. Use Morph A/B for snapshot control. All ten visual scalar targets are available. Choose a scalar that the two scenes can share, since its value also reaches their shaders.

Fade mixes both pictures, Wipe moves left to right, Iris opens from the centre, Luma reveals the darker parts of the destination first and Cut switches halfway. Both buses continue running. The blend is applied to the final output before optical sampling, leaving each bus's feedback history intact. Older projects default to Off.

### Trace visual dependencies

In **Visual Patch Studio**, select a bus and turn on **Trace draft paths**. In **Inspect buses**, use **Trace applied paths** to follow the running graph. Each window keeps its own selection. Click a bus name to move the trace there. Click a cable under **Cable loops** to jump to its source. You can do this during playback without applying the draft or clearing history.

![Draft trace of C with feedback between B and C, A feeding the matte background and D receiving C two ticks later](media/visual-path-trace.png)

In this example, **C** is a Matte pass. It uses the Rings on A for its background. B supplies the foreground and reads C one tick back. D reads C two ticks back.

- **Upstream** lists everything that can reach the selection. Follow the turquoise cables back to the sources.
- **Downstream** lists everything the selection can reach. Blue cables lead to consumers. The heading says whether the selection can reach the output or a transition destination.
- **Cable loops** lists connections on a return path. The pink B and C cables form a loop, so B appears both upstream and downstream of C. The blue cable to D has a delay but no route back. Negative numbers count visual ticks. Auxiliary and matte inputs appear below the diagram.
- **Local history** and **H** mark built-in passes that use their own previous output. Select B in the inspector and choose **Previous B −1** to see the earlier Echo frame. Compare it with **Main C −1** to separate the two sources of feedback.

Unrelated paths dim. The trace shows configured dependencies. A blend at zero can hide a connected source, and a custom shader can ignore its input. Local history covers Echo, enabled Flow smoothing and Smear persistence, active mesh history and simulations that read their previous output. Private frame stores such as Time Machine's buffer are separate.

### Inspect applied buses

Open **Visuals → Visual patch → Inspect buses**. The inspector can stay open while you close Visual Patch Studio. It needs an applied multipass graph and wgpu. If you are starting from an empty project, enable multipass and choose **Apply and clear history** once. An existing graph is ready to inspect immediately.

![D Echo selected with its main input from C two ticks back, alongside current thumbnails for A through D](media/visual-bus-inspector.png)

1. Select a thumbnail to see the latest completed frame on that bus, before the final output transition. Scroll sideways for more buses. The header shows the applied output and any transition destination.
2. Choose **Main**, **Aux** or **Matte** to see the frame that arrived on that cable. For example, **Main C −2** shows what D received from C two visual ticks earlier (33.3 ms at 60 Hz). C's thumbnail still shows its newest frame. Choose **Bus D** to return to the result.
3. Choose **1:1** to inspect source pixels and scroll around a large frame. **Fit** shows the full picture. Transparent areas appear over black. The images are display previews, so floating-point values outside the display range can look identical.

The inspector follows the applied graph while you edit a draft. Selecting a thumbnail leaves the editor selection, projection, optical scan, feedback and movie position alone. If the draft differs, the inspector flags it and keeps showing the applied bus names and routes. History inputs may be empty immediately after a reset. Delays count visual ticks, independent of movie frame rate.

## Desktop movies and projectors

Choose **Export… → MP4**. Set the pattern or chain, loop count, sample rate, release tail and end fade. Apply any pending graph edits before exporting. The worker uses a snapshot of the session. For headless rendering, save the project first and run the following from the checkout.

```sh
./target/release/leviathan-app --render-av examples/first-session.leviathan.json show.mp4 --chain --loops 2 --rate 48000 --tail 2 --end-fade 1
```

- Install FFmpeg with libx264 and AAC on PATH. A headless wgpu adapter is required. The CLI opens neither a window nor an audio device.
- Choose a new MP4 path on a filesystem supporting hard links. Allow space beside it for temporary 24-bit WAV audio, compressed picture and the muxed file. Export publishes only the completed file. Use WAV mode separately for stems or ByteBus CV.
- A fresh graph starts at tick zero, even for projects saved in Free mode. The stereo master feeds the scope and optional audio analysis. The same sample loop drives the score, visual locks, morph and feedback resets. The 60 Hz clock runs through the tail. End fade affects audio and its analysis. Picture runs at the graph resolution (640×360 without a graph), padded to even dimensions for H.264. The final frame can extend past audio by less than one frame.
- Repeated renders use the same sample times. GPU arithmetic, drivers and encoder builds can change pixels or encoded bytes across machines. Record live shader returns before exporting. Live optical feedback requires a capture and blocks offline export.

For performance, toggle **Projector** in the Scene deck, move the window to the desired display and double-click for fullscreen. Double-click again to leave fullscreen or use Escape in that window to close it. The window centres the image with black bars as needed. It displays the same texture as the preview without controls or an extra simulation step. Closing it leaves the main transport running.

To check repeatability with the dependencies installed, run the integration test below. It compares decoded video and audio checksums from two chain renders with a tail.

```sh
cargo test -p leviathan-app --lib export::tests::movie_ -- --include-ignored --test-threads=1
```

## Song scenes

Pause transport and open Song. Add patterns to the chain. Select an entry in the visual strip and change Pattern to a slot S01–S16. Name it and set Plays. The timeline shows cue lengths, active curves and a playhead. Hover a tile for exact timing. Very short and very long tiles have bounded display widths.

For a gradual reveal, set a Wipe between two different buses in Scene, using Grid Y as progress. Assign Grid Y to the first curve in S01 and choose Smooth, 0% to 100%. Add a second curve for Roll. Cue the chain. A four-play entry takes all four passes to complete the transition. To return, put reversed endpoints in S02 on the next entry.

- Pattern leaves all visual inputs alone. Each named slot replaces only the chosen controls after tracker locks and morph. Percentages map across each target's range. For example, 50% roll is zero rotation. The second curve wins on duplicate targets.
- Slots are shared across entries and saved with the project. Chain undo covers slot assignment, moves and repeats. Name and curve edits change the shared definition directly and are outside chain undo.
- These are envelopes for the active graph or shader. They do not swap graphs or reset simulation state. Live playback and offline chain export use the same musical position.

## Release folder

Choose **Export → Release folder** on desktop, or use the command below. Choose a new or empty folder. The existing FFmpeg and wgpu requirements for movies apply, including hard link support. FFmpeg also needs FLAC encoding.

```sh
leviathan-app --render-release song.leviathan.json show --chain --tail 3 --end-fade 2 --stems
```

The worker renders the performance once. Both MP4 and Release folder use the saved project mastering spec when available. The shader reacts to the pre-master mix so lookahead and loudness analysis do not shift visual timing. The 24-bit stereo master.wav feeds both master.flac and the AAC soundtrack of master.mp4. Only the finished release folder is published.

Optional stems and the manifest are included with `--stems`. The stems remain pre-mastering even when the release master is processed. Ordinary WAV stem bundles keep their previous behavior. For a project without a mastering spec, the export uses the mixer output and applies no extra loudness target.

## Image controls

Open [scene-return.leviathan.json](../examples/scene-return.leviathan.json), adapted from the first-session score. In Song, cue the chain and play. The opening wipe spans two plays. The next cue holds the second field and the last reverses the wipe. In Scene, watch the held byte. With audio running, picture brightness moves lane 5 between the Left and Right performance morph snapshots.

1. Select a **Shader return lane** in Scene. OT2 reads the byte as a frame address. Any lane also makes the byte available on Patch Studio’s **SHADER RET** and to the morph control.
2. Pick a **Return source**. Wedge bits preserves the original keyer. Other choices measure final image brightness on the existing 32×18 grid. Lit area counts cells at or above 25% brightness. Centroid X and Y measure brightness-weighted position from the left and top. Motion measures centroid displacement as a fraction of the grid diagonal between accepted readings. Dark frames centre the position and reset motion tracking. The four quadrant choices measure mean brightness inside the outlined region. Drag the centre pad to move the split.
3. Set gain (1–16×) and optional inversion. These apply before recording. **To Morph A/B** mixes the normalized byte into the score’s morph amount. Zero leaves morph untouched, 100% gives the held byte full control. Assign musical targets in Morph A/B. Without a held word, the score controls morph.
4. For offline playback choose **Record return from start**, run the chain, **Keep take**, then save. Export the same chain and lane with the same morph depth. Export replays the held words. A missing or mismatched take leaves morph at its score value.

The input is rendered light, including any transition and feedback, so colour and exposure affect readings. The live path retains the existing next-pulse deadline and holds the previous value on a miss. This is not a count of simulation agents.
