# Performance Morph (A/B Crossfader + Snapshots) — Ratified Design Spec

Status: ratified design spec (updated 2026-12-05 to incorporate review feedback and align with PR #152 `docs/score-controls.md`, PR #156 `optical_reader.rs`, and PR #158 `lane_fx.rs`). Ready for implementation.

## Why

Leviathan has per-step sound locks, per-lane sweeps, named score control lanes
(`docs/score-controls.md`), and a full A/V synthesis + WGSL feedback stack, but
no single macro crossfader that blends a *collection* of audio and visual
parameters between two authored snapshots while a pattern plays.

This feature provides an Octatrack-inspired performance crossfader for Leviathan's
A/V tracker: store up to 8 parameter snapshots, select any pair as **A** and
**B**, and crossfade smoothly between them with one control `m ∈ [0, 1]` — driven
live (mouse / MIDI CC) or automated on the timeline so live playback and offline
WAV/stem export remain bit-for-bit identical.

This is an original clean-room design (`BSD-3-Clause`, see `CLEANROOM.md`). No
Elektron code, terms, or sound data appear in code, UI, or saved projects.

---

## Naming & Shortcuts (Collision Fixes)

- **Feature name:** **Performance Morph** (never "Scene", because Leviathan
  already has a visual/shader **Scene** deck on `F6`).
- **Stored states:** **Snapshots** (`S1`–`S8`, each with a user label).
- **Crossfader:** **Morph** (`m ∈ [0.0, 1.0]`, blending active `A ↔ B`).
- **Keyboard shortcut & placement:** **`F8` is already bound to Patch Studio**
  (`F8` / `Shift+F8` in `crates/leviathan-app/src/lib.rs`). Do **not** bind
  Performance Morph to `F8`.
  - Place a **compact, always-visible Morph strip** (`[A v] ━━●━━ [B v]` + `m`
    readout + `Edit` button) in the workspace bar or bottom performance bar so
    the user can ride the crossfader while watching the Tracker Grid, Mixer
    (`F3`), Scene WGSL viewport (`F6`), or Patch Studio (`F8`).
  - Place the full **Snapshot Assignment Editor** in a toggleable drawer/panel
    (or `F9` / Mixer sub-panel), not an isolated deck that hides the visuals.

---

## Model

### 1. Snapshots (`N = 8`, selectable A/B pair)

- A project holds `MAX_MORPH_SNAPSHOTS = 8` fixed-capacity snapshots, each with:
  - `name: String` (default `"S1"`..`"S8"`, max 32 Unicode characters; UI-only).
  - Up to `MAX_SNAPSHOT_TARGETS = 32` assigned entries `(target, value, depth)`.
- Two snapshot indices are active at once: `active_a: u8` and `active_b: u8`
  (`0..8`). Any pair can be selected on the fly without re-authoring.
- Each entry stores:
  - `target`: a unified `ControlTarget` (see **Unified Addressing** below).
  - `value: f32`: target value in the target's native range.
  - `depth: f32` in `[0.0, 1.0]`: how strongly this snapshot pulls the target
    away from its live base (`0.0` = inert/unassigned, `1.0` = full override).
  - An unassigned target in a snapshot behaves identically to `depth = 0.0`.

### 2. Resolution Formula (Fix for `m = 0` Bug)

> **Why this changed from the initial draft:** The original formula
> `base * (1 - d*m) + ((a * (1-m) + b * m) * d*m)` multiplied the whole blend
> by `d * m`. At `m = 0`, `d * m = 0`, which forced `value(0) == base` and
> erased Snapshot A completely (while introducing a quadratic hump at `m = 0.5`).

Compute each side's effective target relative to live `base`, then linearly
crossfade between them:

```text
eff_a    = base + (val_a - base) * depth_a
eff_b    = base + (val_b - base) * depth_b
value(m) = eff_a * (1.0 - m) + eff_b * m
```

Check every boundary condition:
- **Unassigned in both A and B (`depth_a = depth_b = 0`):** `eff_a = eff_b = base` → `value(m) = base` for all `m` (exact no-op).
- **Assigned in both with full depth (`depth_a = depth_b = 1`):** `m = 0 → val_a`, `m = 1 → val_b`, strictly linear and monotonic in `m`.
- **Assigned only in B (`depth_a = 0, depth_b = 1`):** `m = 0 → base`, `m = 1 → val_b` (classic dry-to-wet performance sweep).
- **Assigned only in A (`depth_a = 1, depth_b = 0`):** `m = 0 → val_a`, `m = 1 → base`.
- **Partial depth (`0 < depth < 1`):** Live edits to `base` remain audible and smoothly blended.
- **Discrete / boolean targets** (such as `BEND freeze`): resolve `value(m)` in `[0, 1]` and snap at `>= 0.5` rather than passing fractional booleans.
- **Non-finite sanitization:** Any non-finite `m`, `val_a`, `val_b`, `depth_a`, `depth_b` clamps/falls back safely to `base` (`depth = 0`).

### 3. Unified Addressing with `ControlTarget` (PR #152 Cohesion)

> **Why this changed from the initial draft:** PR #152 (`docs/score-controls.md`,
> `crates/leviathan-core/src/control.rs`, `crates/leviathan-dsp/src/control.rs`,
> `crates/leviathan-gpu/src/visual_control.rs`) already shipped a bounded,
> allocation-free **91-ID scalar parameter registry** (`ControlTarget::Visual`,
> `ControlTarget::Patch`, `ControlTarget::Voice`) with affine overlays and
> live/WAV parity. Building a second parallel string-keyed parameter system
> would split Leviathan into two competing automation worlds for both humans and
> agents.

Extend `ControlTarget` (in `crates/leviathan-core/src/control.rs`) cleanly
instead of creating a parallel catalog:

| Target family | Parameters covered | Notes |
| :--- | :--- | :--- |
| `Voice { lane, parameter }` | Compact lane macros `params[0..7]` (`0..1`) + existing native voice IDs (OPM/OPZ, Jungle, Membrane, Beater, etc.) | Works across all 24 compact machines (`0..23`, including `FmPercussion`, `Ensemble`, `Bass`, `Sid`) |
| `Mixer { lane, parameter }` *(new)* | `level` (`0..1.25`), `pan` (`-1..1`), `delay_send` (`0..1`), `fx_send` (`0..1`) | Fed through existing `LaneChannel` slew for click-free movement |
| `LaneInsert { lane, parameter }` *(new)* | `mix`, `rate`, `depth`, `tone` (`0..1`) | Drives `crates/leviathan-dsp/src/lane_fx.rs` (`Chorus`/`Phaser`/`RingMod`) |
| `Master { parameter }` *(new)* | `delay_send`, `bend_shift`, `bend_feedback`, `bend_decay`, `bend_freeze` (stepped at `>= 0.5`) | Applied once per sample/frame |
| `Optical { parameter }` *(new)* | `gain` (`0..1`), `scan_hz` (`20..440`), `tone_hz` (`250..8000`), `slit_x` (`0..1`), `slit_spread` (`0..0.45`), `threshold` (`0.05..0.95`) | Drives `crates/leviathan-dsp/src/optical_reader.rs` + `crates/leviathan-gpu/src/optical.rs` |
| `Visual { parameter }` *(existing)* | `z` (`0..1`), `roll` (`-1..1`), `feedback` (`0..1`) + `visual_control.rs` params | Flows through shared `CvFrame` → `VisualUniforms::from_cv` |
| `Patch { node, parameter }` *(existing)* | All registered scalar patch-node params (Aquifer 3D, Dual A/V, ANS, etc.) + `aux_gain` | Comes essentially for free by reusing `ControlTarget` |
| `Performance { parameter }` *(new)* | `morph` (`0..1`), optional `snapshot_a` / `snapshot_b` (`0..7`) | Lets existing `ControlLane` automate the crossfader directly! |

### 4. Timeline Automation (Reuse `ControlLane`, No Bespoke `morph_lane`)

- Because `ControlTarget::Performance { parameter: MORPH }` is a first-class
  `ControlTarget`, drawing or ramping a crossfader move uses the **existing
  score `ControlLane`** (`Set`, `Ramp` in quarter-note beats, `Return` on `Rows`
  or `Notes`).
- **Single source of truth for `m`:**
  - If an enabled `ControlLane` targets `Performance::Morph` and has an active
    overlay, that evaluated `m` owns the crossfader (ensuring exact live ↔
    offline WAV/stem export parity).
  - Otherwise, the live crossfader / MIDI CC drives `m`.
  - Smooth `m` with a short slew (~4 ms) on live mouse/MIDI moves to prevent
    zipper noise; timeline ramps are already sample-accurate.

---

## Resolution Order & Real-Time Architecture

Single, unambiguous evaluation order per audio frame:

```text
1. Evaluate ControlTarget::Performance::Morph (timeline lane or live fader) -> m
2. Base project values (lane_patches, lane_mix, lane_inserts, master, optical, CvFrame)
3. Apply score ControlProgram affine overlays (PR #152)
4. Apply Performance Morph A↔B blend at m (eff_a*(1-m) + eff_b*m)
5. Apply lane sweeps -> voice render -> lane_fx insert -> patch graph -> master / optical mix
6. Publish morphed CvFrame in telemetry -> VisualUniforms::from_cv (picture)
```

### Stack-Budget & RT Allocation Rules (CRITICAL)

- **Do NOT add snapshot arrays inside `SynthRack`!** `SynthRack` is already
  `~266 KiB` against its `272 KiB` stack-headroom assert in
  `crates/leviathan-dsp/src/lib.rs` (for Windows test threads and worker init).
- Instead, store `MorphBank` in its own **`Box<MorphBank>`** on `RtAudioWorker`
  (allocated once at startup, updated via `AudioCommand::SetMorphBank(Arc<MorphBank>)`
  with `RetainedSnapshot` UI-thread drop retention, or `Copy` scalar commands
  `SetMorphValue(f32)` / `SetMorphPair(u8, u8)` — **zero allocations and zero
  `Arc` drops on the `cpal` callback thread!**).
- Pass a compact `&MorphOverlay` (or evaluate directly into effective per-frame
  copies of `LanePatch`, `LaneChannel`, `LaneInsert`, `Master`, `OpticalParams`,
  and `CvFrame`) right before `render_mix`.
- **Fast-path no-op:** Keep a precomputed `has_active_targets: bool` flag for
  the active `(active_a, active_b)` pair so an empty morph bank adds zero
  per-sample overhead.
- **`#![no_std]` rule:** Core morph types (`MorphSnapshot`, `MorphEntry`,
  `MorphBank`, `resolve_morph`) live in `leviathan-core` / `leviathan-dsp` with
  full `#![no_std]` compatibility (no `std::vec::Vec`, no `f32::round`/`floor`).

---

## Save Format (`.leviathan.json`)

Stored under `instruments.performance_morph` with `#[serde(default, skip_serializing_if = "MorphSettings::is_default")]` so legacy projects load identically and default projects emit zero extra JSON:

```json
{
  "instruments": {
    "performance_morph": {
      "active_a": 0,
      "active_b": 1,
      "live_morph": 0.0,
      "midi_cc": null,
      "snapshots": [
        {
          "name": "Dry",
          "entries": [
            { "target": { "mixer": { "lane": 0, "parameter": "delay_send" } }, "value": 0.0, "depth": 1.0 },
            { "target": { "visual": { "parameter": 2 } }, "value": 0.15, "depth": 1.0 }
          ]
        },
        {
          "name": "Cistern",
          "entries": [
            { "target": { "mixer": { "lane": 0, "parameter": "delay_send" } }, "value": 0.75, "depth": 1.0 },
            { "target": { "optical": { "parameter": "gain" } }, "value": 0.45, "depth": 1.0 },
            { "target": { "visual": { "parameter": 2 } }, "value": 0.85, "depth": 1.0 }
          ]
        }
      ]
    }
  }
}
```

- All values validated on load (`active_a < 8`, `active_b < 8`, finite `live_morph` in `0..=1`, finite `depth` in `0..=1`, valid `ControlTarget`, finite `value` within target bounds).
- Note: Rejecting invalid files cleanly on load matches Leviathan's existing `project.rs` validation contract (consistent with `control.rs`, `optical_reader`, and `lane_inserts`).

---

## Ratified Decisions Summary

1. **Snapshot count:** `N = 8` named snapshots, any pair selectable as `A` / `B`.
2. **Destination catalog:** Unified with `ControlTarget` (covering lane macros, mixer channels, lane FX inserts, master/BEND, optical visual→audio reader, visual `z`/`roll`/`feedback`, and existing patch-node controls).
3. **UI placement & key:** Always-visible compact Morph crossfader bar + toggleable assignment drawer/tab (**not** `F8`, which belongs to Patch Studio).
4. **Morph automation:** Single global `morph` scalar (`0..1`) exposed as `ControlTarget::Performance::Morph` so existing `ControlLane` (`Set` / `Ramp` / `Return`) automates it without a duplicate lane format.
5. **Patch nodes:** Supported via the unified `ControlTarget::Patch` path (can be gated to a second PR if keeping Slice 1 minimal, as long as the `ControlTarget` enum shape supports it cleanly from day one).
6. **Visual lanes & Optical Reader in Slice 1:** Yes — morphing `z`, `roll`, `feedback`, and `optical_reader` alongside synth/mixer/FX targets is the core A/V payoff.

---

## Implementation Slices & Verification Gate

- **Slice 1 (Core + DSP + RT + Export + Persistence):**
  - Extend `ControlTarget` (`Mixer`, `LaneInsert`, `Master`, `Optical`, `Performance`), add `#![no_std]` `MorphBank` / `resolve_morph` in `leviathan-core`/`leviathan-dsp`.
  - Wire boxed `MorphBank` + `SetMorphBank` / `SetMorphValue` / `SetMorphPair` in `audio.rs`, offline parity in `export.rs`, and `instruments.performance_morph` in `project.rs`.
- **Slice 2 (UI + MIDI CC + Arm/Record to ControlLane):**
  - Always-visible compact Morph strip (`[A v] ━━●━━ [B v]`), Snapshot editor drawer, optional MIDI CC bind, and "Capture current state → Snapshot A/B" one-click convenience button.
- **Mandatory tests (all 4 CI gates, `-D warnings`):**
  - `no_std` checks (`leviathan-core`, `leviathan-dsp`).
  - Math invariants: `depth = 0` leaves `base` unchanged; `m = 0` yields `eff_a` (NOT `base` when `depth_a > 0`); `m = 1` yields `eff_b`; monotonic linear blend; binary snap at `0.5`; non-finite inputs sanitize safely to `base`.
  - `SynthRack` size-budget assert stays untouched (morph bank boxed outside `SynthRack`).
  - Live ↔ offline WAV export bit-parity for a ramped `ControlLane` targeting `Performance::Morph`.
  - `.leviathan.json` round-trip (default omitted, populated restored, out-of-range rejected).
