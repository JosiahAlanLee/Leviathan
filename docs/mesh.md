# Mesh sources

Open [Rose Window](../examples/rose-window.leviathan.json) and start playback with audio running. The first pattern from First Session drives an eight-wing window on bus A. To hear the same loop while adding trails, change **Display and scan** to B and click **Apply and clear history**. B reads A through Echo with zero delay. The Feedback lane controls the trails.

![Rose Window at 1.35 seconds in the desktop movie export](media/rose-window.png)

## Build a scene

1. Open **Scene → Multipass feedback** and enable four buses.
2. On A, choose **Fields and 3D → Mesh**. Choose Leaded wing, Rose window or Cage lamp. Mesh generates its own image and ignores input routing.
3. Select A under **Display and scan**, then **Apply and clear history**. Save the project to keep your settings.
4. To process the image, set a later bus to read A at delay zero and display that bus. Only color passes between buses. Each Mesh bus clears its own depth buffer every tick.

| Control | Effect |
| --- | --- |
| Yaw and Tilt | Starting angle around the vertical axis and elevation in degrees |
| Orbit | Signed degrees per second at 60 simulation ticks per second. Zero holds the angle. |
| Size | Perspective magnification from 10% to 250%. Leave room for the Zoom and Roll lanes. |
| Light and Power | Key light azimuth and overall brightness. Audio reactivity adds level and onset accents when enabled. |
| Original | Baked face color, metal and roughness with faceted shading |
| Bronze and Porcelain | Uniform material overrides |
| Normals | View-space surface directions as RGB, independent of lighting |

Use [Composition mode](visual-composition.md) for transport-synchronized motion. The desktop preview and movie exporter use the same wgpu pass. The software fallback retains the saved graph but cannot render it. All surfaces are opaque. Wave 1 supports the built-in models only.

## Developer reproduction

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
