# Claude conservatism audit: Leviathan

Date: 2026-12-21

## Scope

Pattern-based review of selected Claude-touched DSP, album-publication code, and documentation, guided by ROADMAP.md and docs/ARCHITECTURE.md. This was not exhaustive. Recommendations only; no guards or source files were changed.

## Findings

### Intentional safeguards to keep

[album.rs](https://github.com/JosiahAlanLee/Leviathan/blob/a5d0d046fa9eee3fa741aaea78f2f4b699ce77a7/crates/leviathan-app/src/album.rs) uses staging guards at lines 55, 60, and 90, a hard-link fallback at lines 102-128, staging validation at lines 224-269, and a reviewed-digest gate at line 353. These protect publication state and reviewed assets. Do not remove them as a style cleanup.

### Simplification candidate: make DSP sanitization visible

[disorder_resonator.rs](https://github.com/JosiahAlanLee/Leviathan/blob/a5d0d046fa9eee3fa741aaea78f2f4b699ce77a7/crates/leviathan-dsp/src/disorder_resonator.rs) describes a conservative spectral guard at lines 320-322, while `bounded()` at lines 571-595 silently clamps values or substitutes defaults. Validate controls at the control boundary and report diagnostics outside the audio callback. Retain cheap finite-value guards required by the real-time DSP contract.

Replace the phrase "conservative spectral guard" with the actual stability or Nyquist reason. The prose should name the constraint rather than the programming temperament.

### Simplification candidate: replace provisional breadth with explicit support

[k2000_layout.rs](https://github.com/JosiahAlanLee/Leviathan/blob/a5d0d046fa9eee3fa741aaea78f2f4b699ce77a7/crates/leviathan-dsp/src/k2000_layout.rs), lines 3-7, describes conservative superset roles pending chart verification. Prefer an explicit per-algorithm support matrix over broad provisional roles. Do not simply delete the validation tests.

## Verification

Documentation-only report. None of the four required Cargo checks was run: `cargo check -p leviathan-core --no-default-features`, `cargo check -p leviathan-dsp --no-default-features`, `cargo build --workspace --all-targets`, and `cargo test --workspace` were all not run. No source file was changed.
