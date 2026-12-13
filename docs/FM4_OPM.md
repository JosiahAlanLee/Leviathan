# FM4 — native Yamaha OPM

FM4 now selects the native YM2151-derived integer channel renderer by default.
The machine ID and slug remain unchanged. The old float FM4 is available only
by choosing **Legacy FM4** explicitly for a lane in the OPM register editor.
Projects without OPM settings intentionally select native FM4. The eight FM4
knobs bend the native register patch and leave it unchanged at their defaults;
see [LANE_KNOBS.md](LANE_KNOBS.md).

## Voice deck

Select an FM4 lane or an FM4 step-machine override, then open **OPM register
editor**. Choose any of the eight algorithms and set feedback, each operator's
MUL, DT1, DT2, TL, KS, AR, D1R, D1L, D2R, RR and AM enable. Set channel
AMS/PMS, LFO frequency, wave, AMD/PMD and C2 noise (chip channel-7 behavior).
The original dual-pair starting tone is not a Yamaha factory patch.
Edits are drafts until Apply; Undo/Redo operate on applied lane settings.
An applied change to an active FM4 lane restarts the voice. The native path
owns its note envelope and responds to gate-off; the legacy one-shot policy
and oversampling switches do not override OPM.

## Synthesis and storage

The compact mono renderer uses the nominal 3.579545 MHz clock, integer phase
and envelope logic, YM3012 digital quantization and shared polyphase output
reconstruction. It bypasses the old FM4 amplitude envelope, SVF, calibrated
gain and fourfold oversampling. There is no added saturation, stereo offset
or stereo widening. The ordinary lane mixer, sends, master bus and deliberate
user-selected processing still apply. Velocity adds attenuation to carrier
operators only (tracker adaptation, not an instrument-specific Yamaha velocity
response). Each lane is an independent OPM channel, not a shared eight-channel
hardware chip; the standalone stereo core is a separate API.

CZ macro, CZ explicit tone and OPM runtime are mutually exclusive in an inline
enum, with the inactive patch retained. This avoids a second chip runtime per
lane and preserves the existing 256 KiB rack compile-time limit. Release tails
clone the captured active state into the preallocated tail store. Project
`instruments.opm` schema version 1 stores per-lane raw register patches and a
legacy mask. Native state is applied in live playback and WAV/stem export.
Existing legacy PCM golden tests explicitly select legacy mode. Register patch
file import (including .opm) and per-step register automation are not yet
implemented.

## Heavy/hvcc boundary

The current generated Pure Data implementation still models the old float FM4.
Heavy export rejects a native FM4 base lane or active FM4 step override rather
than silently translating it to an unrelated sound. Ordinary WAV export is
supported. A native OPM implementation for Heavy/game integration requires
separate work; do not mistake the legacy Pd generator for chip emulation.

## Verification

Standalone OPM core PR #89 passed the workspace CI and Android preview checks
at f3708d1. Those checks do not demonstrate bit-exact upstream parity. Run the
pinned executable comparator described in that PR before making such claims.
For this integration: require the existing no_std/rack-size assertion, all
workspace tests and Android preview; test mode/tone changes, ratchets, held
note releases, both CZ/OPM patch retention, export parity at supported sample
rates, and operator/LFO/noise controls. Hardware recordings are the musical
reference; the historical FM4 sound is not the target.
