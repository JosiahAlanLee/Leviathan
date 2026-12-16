# Movie and image input

**Status:** Approved and implemented. Stills came in #324 and movies in the
pull request that follows it. See [Media](visual-composition.md#media). The
later items below are still open. This is the design note for step 7 of the
TouchDesigner/Jitter build order. Desktop first.

## What it is for

A **Media** bus puts a still image or a movie file into the visual graph, like
TouchDesigner's Movie File In TOP or Jitter's `jit.movie`. Everything already
in the graph can then work on real material:

- Matte and Chroma key filmed footage over a Chladni plate.
- Slit-scan it with the Time Machine.
- Datamosh it with Flow and Smear.
- Remap or Displace with a photographed map.
- Recolour it through a Lookup.

## What a musician does

1. On a bus, choose **Media** in the Sources group of the effect menu.
2. Choose **Open file…**. It works like Open project: a path field, plus
   dropping a file on the window on desktop. The clip joins the project's
   media list, so several buses can show it without decoding it twice.
3. Set Fit, Speed, Start and Ends. The bus shows the clip's name, size,
   frame rate, length and memory use, with a progress bar while it loads.

| Setting | Effect |
| --- | --- |
| Clip | An entry of the project's media list. |
| Fit | **Fit** letterboxes it, with transparent bars. **Fill** crops it to cover the frame. **Stretch** fills the frame and ignores the clip's aspect. **Original** places it 1:1 at the centre. |
| Resolution | The decoded size against the displayed size: **Full**, **Half** or **Quarter**, as for the Time Machine. Lower holds four or sixteen times as many frames in the same memory. |
| Compact | Frames kept as YUV 4:2:0, about 2.7 times as many in the same memory. Added after version 1; see Decoding. |
| In, Out | The part of the clip used, in frames. Only this part is decoded and kept. |
| Speed | −400% to 400%. 100% plays at the clip's own rate, 0% holds the Start frame, and negative values play backwards. |
| Start | Frames after In, shown at tick zero. |
| Ends | **Loop** (the default), **Hold** (play once, then keep the last frame) or **Ping-pong**. |
| Alpha | **Keep** the clip's alpha (PNG, ProRes 4444, VP9 with alpha) or make it **Opaque**. |

## Timing

A movie follows the visual clock, the same 60 Hz tick that the shader sees as
`frame_index`. At tick `t` the bus shows clip frame
`Start + floor(t × Speed × rate / 60)`. Ends then folds that into In–Out. The
calculation uses exact integers on the clip's rational frame rate (24000/1001
stays exact), so:

- Ticks come from the song's sample position. Seeking the song seeks the
  movie, and a render and a live performance show the same frame at the same
  moment.
- 24 fps footage holds each frame for two or three ticks, the 3:2 cadence of
  telecine. Version 1 doesn't blend frames, because blending ghosts motion.
- Free mode counts rendered steps instead, as it does for everything else.
- A visual Reset clears feedback but doesn't restart a movie in Composition,
  where the tick comes from the song. The movie is part of the timeline, not
  of the feedback state. In Free mode, Reset restarts the count, as it does
  for shaders.
- Variable-frame-rate footage is resampled to its average rate, so frame
  numbers stay times.

## Decoding

FFmpeg decodes, as it already encodes for movie export. `ffprobe` reads the
size, rate, length and alpha. `ffmpeg` writes raw RGBA frames into a pipe read by
a worker thread. This adds no Rust dependency, reads every format FFmpeg reads,
and keeps a damaged file's crash inside FFmpeg's own process.

Version 1 decodes a clip **once, into memory**:

- **Size and colour:** frames are decoded at their displayed size (Fit and
  Resolution applied, never larger than the source) as 8-bit display values.
  The conversion uses the file's own colour matrix and range, defaulting to
  BT.709 limited range for HD and BT.601 below it.
- **Random access:** any frame is ready at once. Reverse, ping-pong, seeking
  and scrubbing cost nothing, and a render never waits on the decoder
  mid-stream.
- **Memory cap:** all clips share **1 GiB** by default. The limit is saved with
  the project and shown on every Media bus. A clip that doesn't fit is refused, and the message gives its size: lower
  the Resolution or shorten In–Out. At 1280×720 Full, 1 GiB is about 290
  frames (12 s at 24 fps). At Half it is about 1,160 (48 s).
- **Uploads:** when the frame changes, it goes up with one
  `queue.write_texture` into an RGBA8 texture. A draw then applies Fit into the
  bus. Each Media bus's texture counts against the graph's 256 MiB, like
  stored Time Machine frames.
- **Seeking:** a movie's decode seeks to a second before In. FFmpeg keeps
  the file's own timestamps (`-copyts`), and the frame grid starts at the
  stream's start (`fps=…:start_time=…`). So frame numbers mean the same as in
  a decode from the start, including Matroska's millisecond timestamps and
  streams that don't start at zero. On a 60-second 1080p H.264 clip, In at
  50 s loads in 0.26 s instead of 0.99 s.
- **Image sequences:** FFmpeg's `image2` reader plays a numbered run from its
  first file, with `-start_number` and a `%0Nd` pattern built from that
  name. Any `%` elsewhere in the path is doubled. The run is found by
  listing the folder once, when the image is opened. The frame grid starts
  at zero at the chosen rate, so image N is frame N, and seeking works as
  for movies. A still whose name contains `%` or a glob character is opened
  with `-pattern_type none`, so FFmpeg doesn't read it as a pattern.
- **Compact storage:** with Compact on, FFmpeg writes `yuv420p` instead of
  RGBA, in the file's own matrix at full range (`out_color_matrix`,
  `out_range=pc`). That's 1.5 bytes a pixel, with odd sizes rounding the
  chroma planes up. When the shown frame changes, a GPU pass turns the three
  planes back into the RGBA picture, so the Media shader is unchanged.
  - **Matrix.** A single fixed matrix was ruled out. FFmpeg doesn't convert
    between YUV matrices, and converting SD footage to BT.709 nearly doubled
    the error.
  - **Chroma siting.** Each chroma sample is read at the centre of its two by
    two luma pixels. Against FFmpeg's own RGB on the zoom movie, that gave a
    mean error of 1.1 levels at its own size and 2.8 at Half. Left siting gave
    1.6 and 3.3.
- **Streaming:** with Stream on, a movie's In–Out part is split into blocks
  of two seconds of frames. Each block is an ordinary decode of a shorter
  part, so it seeks and gives the same bytes as the whole decode. It goes
  through the same shared library, so buses streaming the same block in step
  share it. A bus holds the block it shows and the one it needs next:
  - **On the clock,** the next block is the one `frame_at` gives half a block
    of playing time ahead. That handles Loop, Ping-pong, Hold and reverse
    with the playback formula itself.
  - **On a lane,** it's the neighbour in the direction the lane moves.
  - **Letting go.** Dropping a block stops its FFmpeg.
  - **Late blocks.** Live, a block that isn't ready leaves the last frame
    up. Once an export has waited for media, every frame waits for its
    block.
  - **Memory.** Memory counts two blocks for each streamed bus, never shared.
- **Loading:** decoding happens in the background. Until a clip has loaded, its
  bus is transparent black and the progress bar moves. Export waits for every
  clip before rendering tick zero, so renders stay repeatable.

A still image is a one-frame clip. FFmpeg reads PNG, JPEG, TIFF, WebP, BMP and
GIF; an animated GIF is a movie. EXR and other floating-point images are clipped
to display values in version 1.

## Files and portability

- The media list sits in the graph settings. Each entry stores its path, plus
  the size, rate and length from the last probe, so the panel still describes a
  missing file. A path inside the project's folder is saved relative to the
  project, and one outside it is absolute.
- A missing or unreadable file never stops a project loading. Its buses show
  transparent black and name the file. Export refuses, naming every missing
  path, so a render can't silently drop footage.
- A release folder holds rendered pixels, so it needs no copy of the media.
  **Collect media** could later copy clips next to the project.
- Movie soundtracks are not played. Bring sound in through the sampler.

## Safety

Projects are shared files, so a clip path is untrusted input.

- Only a regular local file is opened. FFmpeg gets `-protocol_whitelist file`
  and `file:` plus the absolute path, never a URL, a device or a pipe, and runs
  without a shell. A playlist that reaches for the network fails.
- The limits are checked before memory is committed: 8,192 pixels a side, a
  frame count that fits the memory cap, and a probe that must finish within a
  few seconds.
- Footage can hold flashes and hard cuts that no setting here can remove. The
  flash check applies to exports that use media, as to every piece.

## Android

There is no FFmpeg on Android, so version 1 is desktop-only. A project with
Media buses still opens on Android. Those buses are transparent black, and the
panel says media playback is desktop-only. Stills could later decode through
Android's `BitmapFactory`, and movies through `MediaCodec`.

## Pull requests

1. **Stills.** The Media effect, the media list, a one-frame decode, Fit,
   Alpha, missing-file handling and the safety flags. Tests decode a PNG
   generated by the test, and check exact pixels for every Fit and a missing
   file.
2. **Movies.** Background preload with progress, the timing model (Speed,
   Start, In/Out, Ends), Resolution, the memory cap, and export waiting for
   loads. The test movie, made with FFmpeg's `testsrc`, carries its frame
   number as a grey level. Tests check exact frames at several speeds, for
   every End, after a seek, and in two identical renders.
3. **Later.** Position from a lane, to scrub a movie with a control: done,
   with a Glide limit so a jumping lane scrubs instead of cutting. Seeking to
   just before In: done. Image sequences: done. Compact (YUV 4:2:0) storage,
   for about 2.7× the frames: done. Streaming for clips over the cap: done.

## Open questions, with recommendations

1. **FFmpeg or a Rust decoder crate?** FFmpeg. Movie export already requires
   it, it reads every format, and it keeps crashes out of the app. A crate
   would bring Android closer, but its native dependencies are the same
   libraries.
2. **Memory cap?** 1 GiB, adjustable. Decoding everything first is what makes
   renders exact and reversal free. Long-form footage streams (step 3). A
   streamed bus holds two blocks, and exports wait for them, so renders
   stay exact.
3. **Frame blending for 24 or 30 fps on the 60 Hz clock?** Not in version 1. Hold
   frames, and add a Blend option later if the 3:2 cadence shows.
