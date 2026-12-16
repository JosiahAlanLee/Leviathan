# Mesh sources

Open [Rose Window](../examples/rose-window.leviathan.json) and start playback with audio running. The first pattern from First Session drives an eight-wing window on bus A. To hear the same loop while adding trails, change **Display and scan** to B and click **Apply and clear history**. B reads A through Echo with zero delay. The Feedback lane controls the trails.

![Rose Window at 1.35 seconds in the desktop movie export](media/rose-window.png)

## Model studio

Open **Visuals → Model studio** on a desktop with wgpu. Try **Vessel** first. Drag a point on the right to change its radius and height. Drag the model on the left to orbit it. Double-click the model to reset the view. The camera and the rest-pose preview are private to the editor. The live patch keeps playing with its existing feedback.

![Vessel in Model studio with the 3D preview beside its lathe profile](media/model-studio.png)

### Reshape a moving instrument

1. Open [Nacre](../examples/nacre.leviathan.json), start playback and open **Model studio**. Select **B → Load from bus**. Choosing a destination alone keeps the current model on the workbench.
2. Choose **left_blade** under **Part**, select point 3 of 4 and change **Radius** from 0.25 to 0.60. Try moving the tip as well. The profile affects only that blade. Changing the **bone** material affects every part using it.
3. Click **Stage on B**. In **Visual Patch Studio**, inspect the FOLD clip and bus texture. The draft keeps compatible playback, material settings and modulation. A replacement that cannot play the selected clip returns to a static pose.
4. Click **Apply and clear history** when ready to reset feedback. The reshaped blade now folds under Grid Y control. Its silhouette feeds back into the pattern on A, which colors both wings. Save the project under a new name to keep the result.

### Editing and saving

| Tool | What changes |
| --- | --- |
| **+ Lathe** | Revolve a profile around an axis. Adjust the origin, radius, height and segment count. |
| **+ Sweep** | Move the path of a tube or other fixed profile. Switch between YZ, XZ and XY to edit each pair of coordinates. |
| **+ Loft** | Move section origins in the same projections. Select a section to edit its profile dimensions. All sections need the same number of profile points. |
| **Insert** and **Remove** | Insert a midpoint in the next segment or remove the selected point. At the end, Insert splits the last segment. Keep at least two points. |
| **Undo** and **Redo** | Step through up to 32 edits, including model loads. A continuous point drag counts as one edit. Invalid geometry reverts to the last valid shape. |

Use **Import Armature recipe** for a local [supported JSON recipe](#supported-input). The editor preserves existing joint, clip and copy data. Edit these in the source file. New parts use the first joint when one is available. Large edits rebuild geometry on the UI thread, so prepare complex models before a set.

**Display bus** switches the draft's display and optical scan to the destination. Leave it unchecked to keep a downstream effect on screen. **Revert draft** in Visual Patch Studio discards staged graph changes. Closing Model studio keeps the workbench for this session. Loading a project resets it. Only applied changes are saved with a project. **Copy recipe JSON** also lets you keep an independent copy before applying.

## Build a scene

1. Open **Scene → Multipass feedback** and enable four buses.
2. On A, choose **Fields and 3D → Mesh**. Choose Leaded wing, Rose window, Cage lamp or [Recipe](#armature-recipes). Enable a [bus texture](#live-shader-materials) to map another bus onto the model.
3. Select A under **Display and scan**, then **Apply and clear history**. Save the project to keep your settings.
4. To process the image, set a later bus to read A at delay zero and display that bus. Only color passes between buses. Each Mesh bus clears its own depth buffer every tick.

| Control | Effect |
| --- | --- |
| Yaw and Tilt | Starting angle around the vertical axis and elevation in degrees |
| Orbit | Signed degrees per second at 60 simulation ticks per second. Zero holds the angle. |
| Follow Roll | On by default: the Roll lane turns the model with the other passes. Off keeps it upright. |
| Cutout | Clears the bus to transparent instead of black, so [Over, Under and AlphaMask](visual-composition.md#signal-order) cut the model out. |
| Size | Perspective magnification from 10% to 250%. Leave room for the Zoom and Roll lanes. |
| Light and Power | Key light azimuth and overall brightness. Audio reactivity adds level and onset accents when enabled. |
| Original | Baked face color, metal and roughness with faceted shading |
| Bronze and Porcelain | Uniform material overrides |
| Normals | View-space surface directions as RGB, independent of lighting |

Use [Composition mode](visual-composition.md) for transport-synchronized motion. The desktop preview and movie exporter use the same wgpu pass. The software fallback retains the saved graph but cannot render it. All surfaces are opaque. Only Cutout makes the background transparent.

A picture that turns around its subject makes many viewers motion sick. For a steady view, set Orbit to 0 and turn Follow Roll off. The model then moves only by its own animation, routes and the Zoom lane. Using Roll as an audio control would otherwise turn the whole model.

### Cut a model out of its background

A Mesh bus normally clears to opaque black, so blending it with another bus either hides that bus or lets it show through the model. Cutout gives the model a real edge:

| Bus | Pass | Main input | Aux input |
| --- | --- | --- | --- |
| A | Chladni (or any background) | A, delay 1 | — |
| C | Mesh, Cutout on | A, delay 0 for a bus texture | — |
| D | Process, Composite Over | C, delay 0 | A, delay 0 |

Display D. Over puts the model in front of A. Mix below 100% dims only the background, because a transparent pixel contributes nothing of its own. If a cutout bus is displayed directly, its transparent pixels are black in the desktop preview and in movies.

## Live shader materials

Open [Nacre](../examples/nacre.leviathan.json) and play the chain. The fan carries a moving pattern of colored bands. To see the texture by itself, change **Display and scan** to A and apply. Choose B for the textured fan or C to add trails.

![Three cropped frames from the first pattern of Nacre](media/nacre.png)

The example uses two feedback paths. The Scene shader on A samples the previous image of the fan from B. The brightness of that image moves the bands, so the wings affect their own coloring. B reads the current image from A and also retains a fraction of its own previous color. Grid Y controls the joints, Byte pattern rotates the texture and audio analysis changes the tile scale and mix.

### Put any visual bus on a mesh

1. In **Visual Patch Studio** put Rings on A and Mesh on B. Pick a model. Start with **Original** for the surface.
2. On B select **Bus texture → Paint**, then **Texture from → A** with delay 0. Choose **Object** mapping, set Mix to 90% and display B. Click **Apply and clear history**.
3. Swap Rings for a generator, simulation, processed image or **Scene** with your own WGSL. To feed the result back through a Scene shader, have A read B with delay 1 and use the routed texture in the shader. Delay 0 can only read an earlier bus. A self-route or a later bus needs at least one tick of delay.
4. Try changing the mapping while the mesh moves. Apply after routing or parameter edits. For live movement use the modulation section below.

| Bus texture | Effect |
| --- | --- |
| Off | Uses the original finish. Saved projects default to this setting. |
| Paint | Blends the image into the base color before lighting and highlights. |
| Glow | Adds image brightness to the lit mesh. |
| Unlit | Crossfades from the lit mesh to the image. At 100% the image replaces lighting. |

**Object** projects from three axes of the original mesh and blends by face orientation. The coordinates stay on the part through rig motion and deformation. Each rose petal repeats the wing mapping. **Screen** projects the image across the viewport, visible through the silhouette. **Reflection** samples the image using view direction and the posed surface normal, producing moving highlights. Normals bypasses all bus textures.

**History** blends the previous tick of this mesh bus into the shaded result at the same screen position. It starts black after a clear and only appears inside the current silhouette. Use a downstream Echo for trails outside the shape. A 100% Unlit self-route with empty history stays black until something supplies color. Start with Paint, a lower Mix or an independent source.

### Material modulation

Use the same four mesh routes as geometry. Select **Use lane** in the studio to write row locks or assign a morph. Material controls operate while a bus texture is enabled.

| Target | Response at full positive depth and input |
| --- | --- |
| TextureMix | Adds 100 percentage points, clamped to 0–100%. |
| Tiles | Multiplies scale by four. Negative full scale divides by four. Total scale stays within 10–800% and edges mirror. |
| Spin | Adds half a turn around the center of the image. |
| History | Adds 100 percentage points, clamped to 0–98%. |


## Articulated meshes

Play [Tidal Fan](../examples/tidal-fan.leviathan.json) in Composition mode. On bus A, Grid Y moves the FOLD clip through its poses. Each wing has a hinge at the hub and another at the tip. The whole assembly turns and rises while the tips fold. Field N moves the camera, Byte pattern moves the light and master analysis adds accents.

![Three poses from the first pattern of Tidal Fan](media/tidal-fan.png)

### Put the joints under live control

1. In **Visual Patch Studio** select a Mesh bus and choose **Recipe → Tidal Fan → FOLD**. For a mechanical switch try **Lever switch → THROW_ON**. The other switch clips are THROW_OFF and RATTLE.
2. Choose **Lane** and **Grid Y**, then **Apply and clear history**. Click **Use lane** to select Grid Y in the row editor. This selection alone writes no cells.
3. Set Grid Y to 0 on row 00. On row 04 ramp to 1 over two beats. To play the movement by hand, use **Morph A/B** to assign different Grid Y values to the snapshots and move the morph fader.
4. For eight-bit control, choose **Byte pattern** in place of Grid Y and apply. A held word of 0 selects the first frame and 255 selects the last. Clear or release any existing Byte pattern locks to follow the incoming word. In Tidal Fan the same word will also move the light.

| Playback | Behavior |
| --- | --- |
| Rest | Original geometry, including projects saved before clip playback |
| Once | Run from visual tick zero, then hold the last frame |
| Loop | Repeat every frame count divided by clip fps, interpolating from last to first |
| Ping-pong | Reverse at each end without an extra hold |
| Hold | Select a fixed position from 0% to 100% |
| Lane | Scrub with any visual scalar, including captured performance morphs |

Apply installs the selection and clears history. Timed modes use the 60 Hz visual clock and speed from 1% to 400%. A pattern boundary alone does not restart the clip. Use Composition mode to follow transport or reproduce motion in a movie. Lane mode maps the full control range to the clip. Zero volts on Field M/N and zero Roll select the midpoint. All other visual consumers still receive the same lane.

### Recipe support

See the [Tidal Fan source](../crates/leviathan-app/src/gpu_view/graph/mesh/recipe/tidal-fan.armature.json). Each supported part attaches rigidly to one named joint, defaulting to `root`. List the single root first, followed by children after their parents. Pivots are absolute recipe coordinates. A track can supply degrees around an axis, translation offsets, or both. Keys use frame numbers and smooth or linear easing. Pose transforms precede the mesh modulation routes, so a twist can bend the posed assembly.

An animated recipe supports 32 joints, 32 clips and 128 parts within the existing geometry limits. Clips accept 2–65,535 frames at 1–240 fps. Each active joint adds 48 bytes to the GPU buffer budget. A missing or unsupported rig leaves valid static geometry available. The editor reports rig errors and rejects playback settings that reference an unavailable clip.

Wave 4 covers rigid attachments. Weighted skinning, driven joint constraints and modeling frames are outside this subset. Clip events, joint limits, sockets and collision metadata are not executed. Loading a different recipe resets the clip selection to Rest.

## Mesh modulation

Open [Coil Motion](../examples/coil-motion.leviathan.json) and play the chain. The same 16 rows repeat four times while the camera orbits. Grid Y winds and unwinds the strands, Byte pattern bends them in steps, Field N changes the taper and low frequencies compress the coil. Try disabling audio reactivity to isolate the three authored movements.

![Three frames from the first pattern of Coil Motion](media/coil-motion.png)

### Play one movement

1. Open **Visual Patch Studio**, select bus A and expand **Mesh modulation**. Each Mesh bus has four routes. Each row shows a destination, its input and a signed depth.
2. For a new patch, set the first destination to **Twist**, choose **Grid Y** and set depth to 75%. Click **Apply and clear history** once. In Coil Motion the routing is already applied.
3. Click **Use lane** next to the route. This selects Grid Y in the studio row editor. On an empty pattern set row 00 to 0 with **Set**. On row 04 enter 1, choose two beats and click **Ramp**. On row 0C use **Return** to release control to the underlying signal.
4. For live playing, click **Morph A/B** in the row editor and assign Grid Y to the two snapshots with different values. Use the performance morph fader to move between them. Changing the input value needs no graph rebuild.

A visual lane is shared across the patch. A Byte pattern lock also overrides the incoming word for other consumers of that visual parameter. To try live ByteBus control in Coil Motion, release the Byte pattern locks or disable that control lane for the pattern. Zoom always keeps its normal camera effect, and so does Roll unless Follow Roll is off.

### Depth and range

| Destination | Effect of positive full-scale input at +100% depth |
| --- | --- |
| Twist | Rotate horizontal sections up to half a turn at either end, in opposite directions |
| Bend | Move the ends sideways by 0.65 model units, leaving the middle fixed |
| Taper | Widen the top by up to 75% and narrow the bottom by the same amount |
| Stretch | Increase height by 65% |
| Yaw, Tilt | Add 180° or 90° respectively |
| Size | Increase magnification by 75% |
| Light, Power | Rotate the key light by 180° or double brightness. Normals ignores both. |

Roll and Field M/N are bipolar. Their full ranges are ±π and ±5 V respectively. Feedback reaches full scale at 0.98 and Byte pattern at 255. Other visual inputs run from 0 to 1. Audio level, Low, Mid, High and Onset read the master analysis when audio reactivity is on. Audio inputs have no row editor.

Depth scales each input from −100% to +100%. Contributions to the same destination add and clamp to ±1. Deformations use the posed model height before camera rotation. Extreme settings can push the model out of frame or fold surfaces through one another. Reduce Size or depth if that happens. The shader moves existing vertices. Changes to the number of strands, sections or triangles still require a fresh build and Apply.

## Armature recipes

Open Rose Window and choose **Recipe** on bus A. A new recipe starts with a three-strand coil. Adjust Turns, Strands and Radius, click **Build coil**, then **Apply and clear history**. The radius control uses hundredths of a model unit. Try Tilt 32°, Orbit 32°/s and Power 150%. The coil controls generate a fresh recipe each time. They keep their own temporary values when you change models.

![Three interwoven sweeps in a Leviathan movie](media/coil.png)

**Lever switch** loads Armature's five-part example. To try your own file, paste a local path such as the absolute path to [spindle.armature.json](../examples/spindle.armature.json) into the recipe field and click **Load recipe**. Check the name and triangle count, then apply the graph. If parsing fails, the previous draft stays available. **Copy recipe JSON** puts the current draft source on the clipboard.

![Spindle rendered from the example recipe](media/spindle.png)

Saving the project embeds the applied recipe text. Reopening it builds the buffers from that text, so later changes to the original file require an explicit reload. Use small trusted local files and prepare models before playing live. Loading and generation run synchronously on the UI side. No file access or geometry generation occurs per frame or on the audio callback.

### Supported input

The importer reads geometry and [rigid animation clips](#articulated-meshes) in `armature.recipe.v0.1`. A part needs a name, a material name and shapes. Each material supplies a name, RGBA base color, metallic and roughness in the range 0–1. The mesh pass renders opaque RGB. Rest keeps the original static pose.

| Shape | Inputs |
| --- | --- |
| lathe | Origin, axis, optional up, ascending height/radius stations and segments |
| sweep | Open path, up and a constant profile transported along the path |
| loft | Sections with origin, normal, up and profiles of equal point count |
| copies | A translate list on any supported shape, including a zero offset to keep the original |

Profiles include circle and ellipse with segments, rect, beveled_rect and rounded_rect with corner_segments. Counts may be integers or names in detail.game. The importer rejects unsupported shape fields such as panel_shell, guided_strip, lathe_shell and surface_scatter. It does not check global self-intersection. The baked wing and lamp remain available separately.

Limits per recipe are 64 KiB of source and 32,768 vertices after copies. Use up to 96 segments for circles and ellipses, 32 per rounded corner, 256 lathe stations or sweep points, and 128 loft sections.

The vector math, profile validation, sweep frames and lever switch fixture come from [Armature 78bddcb](https://github.com/JosiahAlanLee/Armature/tree/78bddcb7629dbe27274990388ce52782d0689017), copyright (c) 2026, Josiah Alan Lee, under [BSD-3-Clause](../LICENSE).

## Rebuilding the baked models

The [Armature source snapshot](https://github.com/JosiahAlanLee/Armature/tree/ab712f4a06ec56c24fc61dde4dec8fc86a95b042) supplies the recipes and offline geometry builder under BSD-3-Clause. Copyright (c) 2026, Josiah Alan Lee. See [LICENSE](../LICENSE). Leviathan builds and runs with the checked-in buffers alone.

From the Leviathan root with that snapshot in a sibling Armature checkout, using the default Cargo target directory, run

```sh
(cd ../Armature && cargo build --release --locked --workspace)
A=$(cd ../Armature/target/release && pwd)
rustc --edition=2021 tools/bake_armature.rs -L "$A" -L "dependency=$A/deps" \
  --extern armature_core="$A/libarmature_core.rlib" \
  --extern armature_recipe="$A/libarmature_recipe.rlib" -o /tmp/bake-armature
/tmp/bake-armature ../Armature
cargo test -p leviathan-app --lib -- mesh:: --include-ignored
```

The last command needs a wgpu adapter. The baker selects wing and leadwork from leaded_glass and the surface parts of cage_lamp, maps Y/Z/X to right/up/depth, centers the bounds and scales to unit radius. Each little-endian vertex has eight floats for position, RGB, metallic and roughness. Each triangle uses three little-endian u32 indices. Rose draws eight instances of the same 732-triangle wing. The lamp has 3,756 triangles.
