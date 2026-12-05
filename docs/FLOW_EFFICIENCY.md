# Host processing efficiency

The tracker, patch runtime and feedback renderer keep their existing sample,
frame and stereo behavior. These changes remove repeated host work at three
boundaries.

## Patch layout and audio configuration

`StudioFrameActions::layout_changed` records saved node positions and window
layout separately from `graph_changed`. Dragging a node updates the project
snapshot, so its position survives saving and reloading. It does not enqueue
`AudioCommand::SetPatchGraph`, compile the graph in the callback, or reconcile
processor state. Pan and zoom remain view-only operations.

Module parameters, wires, bypass, graph enable and auxiliary gain still use the
validated graph installation path. UI history that restores only positions or
window layout should set `layout_changed`; changes to the audio configuration
should set `graph_changed`.

## Feedback texture ownership

`GpuPingPong` registers both native feedback targets with egui during creation.
Each completed pass returns the registered ID for its destination target. This
avoids rebuilding an egui sampler and bind group for every feedback frame.

Both IDs remain valid across ping/pong swaps, shader replacement and feedback
clearing. `GpuPingPong::drop` releases both registrations from the shared egui
renderer before its own texture resources are dropped. The feedback dimensions,
render cadence, front/back selection and probe scheduling remain unchanged.

## Telemetry backpressure

The audio worker checks the telemetry ring's capacity before assembling a
snapshot. When no slot is available, it continues rendering audio, capture,
shader clocks and scope history without constructing a payload that cannot be
published.

The publication conditions and FIFO remain the same. Queued musical and control
information is not coalesced into a display-only latest value. Gate retry state
and accumulated master peaks are acknowledged or cleared only after a successful
push. Normal publication resumes when the UI drains the ring.

## Regression coverage

- A rendered node-header drag changes the saved position without sending an
  audio graph command; an actual graph edit still sends one.
- The existing scaled-canvas hit test checks the new layout-only action.
- A saturated telemetry ring assembles no snapshots, retains queued entries in
  order, and resumes transport acknowledgements after draining. Its stereo
  samples and all digital shader CV channels match a continuously drained worker
  exactly. The master-peak regression verifies peaks survive backpressure.
- The optional wgpu probe checks both persistent texture IDs, alternating
  destinations, accumulated feedback through shader replacement, feedback clear,
  and removal of both native registrations on drop. Run it on a host with a wgpu
  adapter using:

  ```sh
  cargo test -p leviathan-app --lib \
    gpu_view::tests::wgpu_shader_probe_reads_rendered_texels_in_bit_order \
    -- --ignored --exact
  ```

The code and regression tests establish which work is removed and which output
is preserved. They do not establish a measured speedup or audio-device deadline
guarantee.

## Local verification

The integrated release application-library suite passed **232 tests**, with
two existing ignored tests and zero compiler warnings. The normally ignored
wgpu probe was then run explicitly against Mesa lavapipe Vulkan and passed:
both IDs stayed registered while alternating targets, feedback survived shader
replacement, clearing reset the feedback, and both IDs were removed on drop.
The native desktop flow is checked again on the combined series. The PR's CI
runs the no-std checks and complete workspace build/tests on Linux, macOS and
Windows, plus the Android preview build.
