# FM4: explicit OPZ / TX81Z backend

This integrates the standalone YM2414 core from #98 into the existing FM4
machine. Existing FM4 projects still select native OPM by default, or the
previous explicit legacy selection. No machine ID or macro mapping changes.

## Editor and project compatibility

Select an FM4 lane or step-machine override and open the register editor in
the Voice deck. Select OPM / YM2151, OPZ / TX81Z, or Legacy FM4. Apply commits
the selection and patches together; Revert, Undo and Redo retain both
independent register patches. Switching back to OPM restores its saved
tone. A change to the selected backend or its active register patch
restarts a held FM4 voice; existing spill tails keep their captured state.

OPZ offers eight original authored presets, all eight algorithms, feedback,
eight operator waveforms, coarse/fine ratios, fixed frequency coarse/range,
detune, attenuation, key scaling, envelope rates/levels, envelope shift,
pseudo-reverb, both LFOs including key sync, and optional virtual channel-7
noise. Nominal fixed frequency is displayed in Hz from the register encoding.
O1 envelope shift is inactive in the model. The compact path is mono;
native register output flags are retained for standalone use but rack
stereo pan remains controlled by the existing mixer.

The version-1 instruments.opm block is extended additively with opz_lanes
and opz_patches; older files omit these and remain OPM/legacy. Backend
masks must not overlap, and patch fields must fit their register widths.
Older builds cannot play OPZ settings; do not expect an older executable
to reproduce an OPZ project. In both native FM modes the FM4 knobs
bend the register patch, neutral at their defaults (see LANE_KNOBS.md). No hardware SysEx
import, TX81Z performance mode, shared eight-channel chip simulation,
or per-hit register patch automation is added here.

## Runtime and verification

The compact OPZ voice shares the mutually exclusive chip runtime enum with
CZ, OPM and Jungle. Its patch is retained across resets and backend changes.
It uses the corrected nominal-Hz scaling from #98, not the pinned-reference
compatibility scale. It bypasses legacy FM envelope, filter, calibration
and oversampling, retaining the existing mixer and effects. The original
256 KiB SynthRack assertion remains unchanged; integration CI must verify
the additional state fits it. The existing application command and project
snapshot path now carries both patches and the selected backend to native
live and WAV/stem rendering. Heavy/hvcc rejects both native FM modes.

Tests cover additive loading, conflicting flags, register validation,
backend switching and patch retention, editor visibility and legacy-only
oversampling controls. Existing persistence and multi-rate live/export
fixtures exercise OPZ as well as OPM. The standalone core passed #98 CI;
the new integration needs its own workspace and Android checks. Physical
TX81Z fidelity and executable upstream differential parity remain unverified.
See [YM2414_OPZ.md](YM2414_OPZ.md) for the core's verification boundaries.
