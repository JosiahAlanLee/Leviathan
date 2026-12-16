# Per-bus Scene shaders

**Status:** Proposed. Design note for step 8 of the TouchDesigner/Jitter build
order, before any code.

## What it is for

Today every Scene bus runs the same WGSL: the Scene shader loaded in Scene
(F6). Two Scene buses can differ only in what they read. In TouchDesigner each
GLSL TOP has its own code, and in Jitter each `jit.gl.pix` has its own. With a
shader per bus, a patch can:

- Keep a feedback shader on A and run a hand-written kaleidoscope on B that
  reads A.
- Write small single-purpose shaders, such as a threshold, a polar warp or a
  custom key, and chain them like built-in effects.
- Use several `.wgsl` files from a library in one piece, instead of merging
  them into one file.

## What a musician does

1. On a Scene bus, a new **Shader** row shows **Scene shader**: the shared one,
   as today.
2. Choose **Load .wgsl…** in that row, or drop a `.wgsl` file on the row. The
   file joins the project's shader list and that bus runs it. Other Scene
   buses don't change.
3. The row's menu lists every shader in the project, so another bus can run
   the same one. Choosing **Scene shader** puts the bus back on the shared one.
4. Edit the file in any editor. When it's saved, the bus recompiles in place
   and keeps its history. A shader that doesn't compile leaves the last good
   version running and shows the error on the bus, as hot reload does today.

| Setting | Effect |
| --- | --- |
| Shader | **Scene shader**, the shared one and the default, or an entry of the project's shader list. |

Dropping a `.wgsl` file anywhere else on the window still loads the shared
Scene shader, so existing habits and projects keep working.

## The contract

The contract doesn't change. A bus's own shader is compiled against the same
pipeline layout as the Scene shader and checked by the same
`validate_wgsl_contract`:

- `vs_main` and `fs_main`.
- Group 0:
  - binding 0: `VisualUniforms`;
  - binding 1: the routed input;
  - binding 2: the sampler;
  - binding 3: the bus's own previous frame;
  - bindings 5 and 6: the Helix and Kinetic buffers.
- Group 1: the audio texture, the analysis uniforms and the spectra.

Any shader that runs as the Scene shader today runs on any bus, and the
starter it exports works unchanged.

Bindings 4 and 7 carry a second and third input. Process, Matte and others
route them. On a Scene bus they repeat binding 1 today. Part 3 lets a Scene
bus with its own shader route them, so one shader can combine three buses,
like a GLSL TOP with three inputs.

## Compiling and errors

- **Once per shader.** When the graph is applied, each list entry that a
  Scene bus uses compiles to one pipeline. Buses running the same entry share
  it, and unused entries aren't compiled. A Scene bus without its own shader
  uses the shared pipeline, as today.
- **Live edits stay live.** Hot reload and loading a new version recompile one
  pipeline and swap it in. The graph isn't rebuilt and no history is cleared.
- **A broken shader doesn't stop the project.** Suppose a bus's shader doesn't
  compile when a project opens or a graph is applied. That bus is transparent
  black and shows the shader's name, with the compiler's message, line and
  column. The other buses run. A missing Media file behaves the same way.
- **Exports refuse it.** Export movie and `--render-av` refuse a graph whose
  shaders don't all compile, and name every bus and file. `--validate`
  checks each shader's contract and parses it with naga, which wgpu already
  builds, so errors show on a machine without a GPU.

## Files and portability

- **The project stores the source,** as it stores the Scene shader today.
  Renders are the same on another machine, and a project never depends on a
  file beside it.
- **Each entry also keeps the path it was loaded from.** Inside the project's
  folder the path is relative, as media paths are. It is used only for hot
  reload and **Reload**.
- **Opening a project runs the saved source,** even if the file has changed
  since. Hot reload picks up the file the next time it's saved, and
  **Reload** reads it at once.
- **Limits:** 256 KiB a shader, as today, and at most 16 entries, one per bus.
  A project carries at most 4 MiB of WGSL.
- **Projects saved before step 8 open unchanged.** Every Scene bus uses the
  shared shader, and a graph with no per-bus shaders saves exactly as before.
- **Android:** nothing here is desktop-only. wgpu compiles the saved source.
  Hot reload needs a file to watch, so on Android a bus runs the saved source.

## Safety

- **Shaders are contained.** A shader is project data. wgpu's validator
  checks it before the driver sees it, as for the Scene shader. It can't
  reach files, the network or other processes.
- **Slow shaders.** A shader that runs too long can stall the GPU, as the
  Scene shader can today.
- **Flashes.** Custom shaders can flash. The flash check applies to exports
  that use them, as to every piece.

## Pull requests

1. **Per-bus shaders.** This part covers:
   - the shader list in the graph settings;
   - the Shader row, with Load and the menu;
   - one compile per entry;
   - the per-bus error, and the Export and `--validate` refusals;
   - the shader's name on its bus in the inspector.

   Tests:
   - A graph without the field round trips byte for byte.
   - Two Scene buses with different shaders give exact pixels. One draws a
     solid colour, the other inverts its input.
   - A bus without its own shader still follows the shared one.
   - Two buses on one entry compile one pipeline.
   - A broken shader leaves its bus black, names it, and stops an export.
2. **Hot reload per bus.** Each entry's file is watched and recompiled in
   place. History is kept, and the last good pipeline stays on an error. This
   part also adds dropping a file on the Shader row, and Reload.

   Tests:
   - An edit changes only its bus, and a feedback trail continues across the
     swap.
   - A broken edit keeps the old picture.
3. **Second and third inputs.** A Scene bus with its own shader routes
   bindings 4 and 7, with the same From and Delay controls as Matte. The
   starter template documents them.

   Tests: one shader combining three buses gives exact pixels.

Each part has a demo on Cistern Square, with buses running their own small
shaders, flash-checked.

## Open questions, with recommendations

1. **Store the source, or link to the file?** Store the source and remember
   the path. Projects stay whole, and renders don't change when a file is
   edited later or missing on another machine. The path keeps hot reload
   working.
2. **Keep the shared Scene shader?** Yes, as the default for every Scene bus.
   Single-pass Scene also runs it, and Patch Studio's Chladni and Aquifer
   toggles switch it. Folding it into the list would change every existing
   project.
3. **Part 3 in step 8?** Yes. The routes already exist, so it costs little,
   and it's what makes compositing shaders possible.
4. **Named parameters for a shader?** These would be like a GLSL TOP's uniform
   pages, or the morph targets in `docs/IDEAS.md`. Later: they need a way to
   declare uniforms in WGSL, and a panel to show them.
5. **Switching a bus's shader from a Song scene?** Later, with the scene
   library in `docs/UI_SPEC.md`.
