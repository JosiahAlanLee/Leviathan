# LumaKeyer (LMK): shader-return upgrade

**Status:** spec complete. The comparator core (`crates/leviathan-dsp/src/luma_keyer.rs`) is in the tree. The four integration slices below are not built yet.

**Authorship:** the idea and the core came out of the Codex/DeepSeek R&D thread on 2026-12-08. Claude checked the design against main at `7d1502f` and finished it.

## Goal
Turn the rendered picture into a ByteBus word, so the image becomes a patch source. The LumaKeyer reads the brightness of eight wedges around a centre point and sets one bit per wedge.

It's the inverse of the Spectrum → Byte node: audio-to-byte and video-to-byte meet on the same bus. Think of it as an analog-to-digital converter for brightness:
- the wedge brightness is the analog value;
- the comparators are the converter stages;
- the byte is the digital output.

## Architecture: an upgrade, not a second route
Main already has a picture-to-byte path, the **clocked shader return** (#39, `crates/leviathan-app/src/shader_bus.rs`; user docs in `docs/REFERENCE.md#clocked-shader-return`):
- Eight probe points sit on a circle around the frame centre. **Probes** rotates them.
- A shared **Threshold** turns each point's luma into a bit.
- On every ByteBus edge, the audio clock publishes a `Request`. The visual side copies eight texels and answers with a `Reply`.
- The audio side latches the reply on the next edge. A late or missing reply holds the last word.
- The held word drives OT2's FramePos on the routed lane, and can feed back through the Lookup.
- **Record return** stores the word on each pulse as a `Take`. WAV export replays the take, because offline render can't see the GPU.

The LumaKeyer upgrades that path in place. There's no new node and no second readback:

| Today | After |
|---|---|
| eight single texels | eight **wedge means** |
| a fixed threshold, no hysteresis | per-bit **hysteresis** and a threshold **offset** |
| the centre fixed at the frame centre | a movable **centre** |
| the word drives OT2 FramePos only | the word is also a **patch source** |
| takes record the word per pulse | **unchanged** |

Because takes still record the final word on each pulse, exported WAVs replay exactly what was heard live, hysteresis included.

## Ratified decisions (owner, 2026-12-08)
1. **Probe layout:** 8 radial wedges around a centre.
2. **Encoding:** binary, one independent bit per wedge.
3. **Threshold:** one shared threshold. A control offset moves all eight bits together.
4. **Source stopped or absent:** hold the last latched word.
5. **Hysteresis:** a separate value per bit.

### Changed from the first draft, and why
- **No standalone `PatchModule::LumaKeyer`.** It would have duplicated the shader return and lost export parity.
- **No per-video-frame latching.** The return latches on ByteBus pulse edges, which keeps live and export identical. An unpatched clock would have latched once per video frame, which export can't reproduce.
- **"CV 1–3" become control-lane parameters.** CvFrame has no generic CV inputs on the app side, where the return's clock runs. Control lanes (steps, ramps, LFOs) already drive picture-reading parameters such as `OPTICAL_THRESHOLD`, and export evaluates them too.
- **Wedge order keeps the existing bit positions.** Wedge *k* is centred on today's probe point *k*: bit 0 at 3 o'clock, then clockwise on screen, turned by **Probes**. So existing projects keep their bit layout. (The draft had "clockwise from top", with no strong preference.)
- **The threshold stays a `u8`, default 112.** Wedge means are compared against `threshold / 255`. The draft's 0.5 would have moved every existing project's default (112 ≈ 0.44); the owner can still choose 128.
- **The mean-luma CV output is deferred.** Takes record only the word, so a mean-luma signal couldn't be replayed in export without extending the take format. See Deferred.

## Design

### 1. Wedge geometry
All of this is in pixel space, so the wedges are true 45° sectors on any aspect ratio.
- **Centre:** `centre = (cx · width, cy · height)`. `cx` and `cy` are normalised and default to 0.5.
- **Angle:** `θ = atan2(y − cy_px, x − cx_px)`, with screen y pointing down. So θ increases clockwise, and θ = 0 is 3 o'clock.
- **Wedge index:** `k = floor(wrap(θ − rotation° + 22.5°, 360°) / 45°)`. Wedge *k* is centred on today's point *k*.
- **Dead zone:** samples closer than `0.04 · height` to the centre belong to no wedge, because all eight wedges meet there.
- **Wedge value:** the mean luma of its samples, `(54r + 183g + 19b) / (256 · 255)`, the same weights as `Probe::reply` today.
- **Empty wedges:** a wedge with no samples (possible with the centre near a corner) reads 0.

### 2. Luma grid: one readback, as today
The picture is reduced to a fixed grid of **32 × 18 cells**. Each cell holds the mean luma of its region of the frame.

**GPU backend** (`gpu_view.rs`):
- A small render pass draws the feedback target into a 32 × 18 `Rgba8Unorm` texture. Each output texel averages its source cell with a 4 × 4 grid of bilinear taps (64 texels a cell).
- **One** `copy_texture_to_buffer` of the whole 32 × 18 region goes into the existing `ProbeReadback` buffer:
  - `bytes_per_row` = `COPY_BYTES_PER_ROW_ALIGNMENT` (256), 18 rows, about 4.6 KB;
  - this is one aligned 2D copy, not the packed 1 × 1 copies that misbehaved on Metal (see the comment on `PROBE_STRIDE`).
- `map` and `poll` stay asynchronous and non-blocking, exactly as today.

**Software backend:** computes the same 32 × 18 means directly from the `rgba` surface buffer. Exact box means are fine; it needn't match the GPU bit for bit, since both are live sources and export replays takes.

**Wedge assignment** runs on the visual thread for both backends. One shared function, `shader_bus::wedge_means(grid, centre, rotation, width, height) -> [f32; 8]`, uses each cell's centre point for θ and the dead-zone test. Both backends call it, so they agree on geometry.

### 3. Request and reply
```rust
pub struct Request {
    pub epoch: u64,
    pub pulse: u64,
    pub word: u8,          // unchanged: the word the shader draws
    pub centre: [u16; 2],  // new: normalised centre, 0..=65535 (default 32768)
}
```
`Request` stays `Copy + Eq`, because `Clock::reply` matches replies by request equality. That's why the centre is a `u16` pair, not floats.

```rust
pub struct LumaReply {
    pub request: Request,
    pub wedges: [f32; 8],  // 0..=1, wedge order as above
    pub rotation: u16,
}
```
- `Probe` carries the request, the rotation and the centre, and **no threshold**: thresholding moves to the audio side.
- `Probe::points` stays, for drawing the wedge markers in Scene.
- `viewport.take_probe_result()` returns `LumaReply`.

### 4. The clock: comparator stage
`shader_bus::Clock` gains a `keyer: leviathan_dsp::LumaKeyer` and keeps `pending: Option<LumaReply>`.

In `Clock::step`, when the pending reply's pulse is due:
```text
keyer.set_threshold(threshold_u8 / 255)        // Patch.threshold
keyer.set_offset(resolved_offset)              // control lane, −1..=1
keyer.set_hysteresis(k, hysteresis_u8[k] / 255) for k in 0..8
word = keyer.update(LumaProbe { wedges })
status.latched = Some(Reply { request, word, rotation })
```
- **`status.latched` keeps its type `Reply { request, word, rotation }`.** So `frame()`, `output_frame()`, the recorder, the Scene markers and OT2 FramePos all stay unchanged. Only the word's origin moves from the visual thread to the audio clock.
- **A missed pulse doesn't advance the comparator.** The held word stays, and `missed` counts, as today.
- **Reset:** the keyer is reset (all bits low, held 0) wherever the clock already drops its latch: `set_route` with a new lane, `reset_transport`, and the edge after `clear_field`. A fresh run therefore always starts from the same state.
- **Controls:** the threshold offset and the centre are resolved once per pulse by the caller (audio.rs), with the same helper that resolves `OPTICAL_THRESHOLD`. They're passed to `step` as a small `ReturnControls { offset, centre }` value. `step` copies the centre into the published `Request`.

### 5. Settings and control lanes
`shader_bus::Patch` (saved with the project; `#[serde(default)]` keeps old projects loading):

| Field | Type | Default | Notes |
|---|---|---|---|
| `rotation` | `u16` | 0 | existing; turns the wedges |
| `threshold` | `u8` | 112 | existing; now compared with wedge means |
| `hysteresis` | `[u8; 8]` | `[5; 8]` | new; 5/255 ≈ 0.02 of full scale, per bit |
| `centre` | `[u16; 2]` | `[32768, 32768]` | new; the frame centre |

`is_valid` gains no new limits: every `u8` and `u16` value is valid.

Control-lane parameters live in the picture-reading family, `ControlTarget::Optical`, in the unused ids after `OPTICAL_THRESHOLD` (0x835):

| Constant | Id | Range | Effect |
|---|---|---|---|
| `RETURN_THRESHOLD_OFFSET` | 0x836 | −1..=1, base 0 | added to the threshold (`LumaKeyer::set_offset`) |
| `RETURN_CENTRE_X` | 0x837 | 0..=1, base from `Patch.centre` | wedge centre x |
| `RETURN_CENTRE_Y` | 0x838 | 0..=1, base from `Patch.centre` | wedge centre y |

The morph and control-lane UIs list them next to the optical parameters (`morph_ui.rs`, `control_lanes_ui.rs`), named "Return · Threshold offset", "Return · Centre X" and "Return · Centre Y".

### 6. The return as a patch source
- **New source:** `PatchSource::ShaderReturn`, of kind ByteBus. It carries the held word, with a clock high on each pulse that has a valid word, which is exactly `ReturnFrame`'s word and clock.
- **Delivery:** through `CaptureSamples` next to `ot2_frame`:
  - add `shader_return: Option<(u8, bool)>` (word, clock);
  - audio.rs fills it from `Clock::output_frame`;
  - export fills it from `Replay::step`;
  - so live and export feed the patch the same bytes.
- **In the patch runtime:** `read_bus_input` gets a `ShaderReturn` arm beside `TrackerByteBus`.
- **Patch Studio:** the source appears in the left rail beside Tracker ByteBus.
- **Requires a route.** The return runs only while it's routed to a lane: `Clock::step` returns early without a lane, and takes are keyed by lane. Choosing a lane without OT2 is allowed; then the return only feeds the patch. Scene labels this case "return → patch only".

### 7. Record and replay
- `Recorder::push`, `Take` and `Replay::step` don't change. The recorded word is the comparator's output, so export reproduces the live result exactly.
- `CaptureSamples.shader_return` is filled from the replay during export (section 6).
- The `shader-bytebus.wav` CV export is unchanged.

### 8. Scene UI
- **Probes** (rotation) and **Threshold** stay where they are.
- **New:**
  - a **Hysteresis** knob that sets all eight bits, with a disclosure to edit each bit;
  - a **Centre** XY pad, with a reset to the middle.
- The markers become eight wedge outlines from the centre. Lit wedges are filled, matching the last latched byte as the dots do today.

### 9. What changes for existing projects
- **Recorded takes:** unchanged byte for byte.
- **The live return:** changes from single texels to wedge means. The bits sit in the same places, but each one now reads a whole sector, so it responds more steadily and a little differently.
- With the defaults (threshold 112, hysteresis 0.02, centre middle), no other setting changes. This follows the project rule that a new behaviour becomes the default straight away. There's no "legacy points" mode.

## Slices
Each slice is one PR, and builds on the one before.

1. **Wedge probe.** This slice changes only what is measured; the reply format and the thresholding stay where they are.
   - **1a, software backend:** `luma_grid_from_rgba`, `wedge_means` and `Probe::reply_from_grid` in `shader_bus.rs`. The visual side still thresholds, now on wedge means, and still returns today's `Reply { word }`.
   - **1b, GPU backend:** the 32 × 18 luma grid pass and its single readback, feeding the same `reply_from_grid`.
2. **Comparator stage.**
   - `LumaReply` and `Request.centre`; thresholding moves from the visual side to the audio clock;
   - `LumaKeyer` in `Clock`; `Patch.hysteresis` and `Patch.centre`;
   - the reset rules;
   - the three control-lane parameters and `ReturnControls`;
   - Scene controls and wedge markers.
3. **Patch source.** `PatchSource::ShaderReturn`, `CaptureSamples.shader_return` (live and export), the Patch Studio rail entry, and the "patch only" label.
4. **Docs.** `docs/REFERENCE.md#clocked-shader-return` updated, and the README table entry.

## Verification (per slice)
- **Slice 1:**
  - `wedge_means` on synthetic grids: one lit sector gives one wedge high;
  - rotation by 45° moves it by one bit;
  - centre near a corner: empty wedges read 0;
  - dead-zone cells are excluded;
  - the software and GPU grids of the same frame agree within 2 % per wedge (`gpu_view` adapter test, ignored without an adapter, like the existing wgpu probe test);
  - the existing `shader_bus` and `gpu_view` probe tests are ported to `LumaReply`.
- **Slice 2:**
  - a wedge hovering at the threshold doesn't chatter with hysteresis, and does without it;
  - the offset moves all bits;
  - a missed pulse holds the word and doesn't advance the comparator;
  - reset after `reset_transport`, a lane change and `clear_field`;
  - control-lane offset and centre change the word as expected;
  - record → `Take` → `Replay` reproduces the live words exactly, through a run with hysteresis active.
- **Slice 3:**
  - a patch reading `ShaderReturn` sees the same bytes live and in export for the same take;
  - unrouted gives no signal, not a zero word.
- **All slices:** the CI commands (`cargo build --workspace --all-targets`, `cargo test --workspace`, and the two `--no-default-features` checks). `luma_keyer` stays `no_std`.

## Deferred
- **Mean-luma ADC mode** (8-bit quantised mean brightness): it ignores the wedge layout and wants one global hysteresis. It needs its own small review.
- **Mean-luma CV output:** needs a take format that records more than the word, or it would break export parity.
- **Optical reader as a source:** the optical reader already reads the full frame (`OpticalReadback`). Pointing the LumaKeyer at it is a later choice.

## Core already in the tree
`crates/leviathan-dsp/src/luma_keyer.rs` (`no_std`):
- `LumaProbe`: the eight wedge means, with `mean()` and `sanitized()`;
- `WedgeComparator`: rises at the threshold, falls at threshold − hysteresis;
- `LumaKeyer`: shared threshold, offset, per-bit hysteresis, held word.

Its unit tests cover the mean, sanitising, comparator edges, the radial word, the offset and per-bit hysteresis. Slice 2 adds a `reset()` to `LumaKeyer`. Today the reset can only be done by building a new keyer, and that's an option too.
