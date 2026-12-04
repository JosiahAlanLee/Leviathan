# Genesis: separate source, conversion, board and speaker

This is a modular DSP split of the supplied December 2026 Genesis/CRT patch,
not a rack-wide instrument preset. The four boundaries are explicit:

| Module | Input | Output |
| --- | --- | --- |
| OPN2 register engine | Register writes, native clock | Six stereo channel slots, before DAC transfer |
| Native DAC | Six channel slots at native rate | Stereo integer chip bus |
| Genesis motherboard | Arbitrary stereo host-rate audio | Stereo line out |
| CRT speaker | Arbitrary stereo host-rate audio | Mono or stereo speaker signal |

The native DAC transfer is nonlinear per multiplexed slot before summation.
It cannot be faithfully replaced by a post-mix distortion. Linear 9-bit,
NMOS ladder and linear 14-bit modes select both carrier format and transfer.
The NMOS idle offset is preserved on the native bus; optional explicit constant
offset removal is available at the resampler. No extra normalization or
hard clipping is applied by the resampler beyond native conversion.
The independent PCM effect (8-bit latch/clock/jitter or 9-bit linear/ladder)
accepts arbitrary host audio; it is a creative effect, not the native
channel-six register protocol. It uses a shared stereo latch clock, no
unexplained pan, and optionally prefilters before latching.

Board profiles retain the submitted VA2, VA6 and Model 2 nominal filter and
preamp parameters. The TV processor retains the 13-inch mono and 20-inch
stereo models. Mono is an equal-weight sum; stereo crossfeed is symmetric
and applies only in the explicitly selected CRT profile. The reflection
history covers the full supported host-rate range through 384 kHz.
These analog models are provisional approximations, not circuit measurements.

## Standalone API

```rust
use leviathan_dsp::{
    genesis_dac::{NativeDac, PcmDac, PcmMode},
    genesis_board::{BoardModel, GenesisBoard},
    crt_speaker::{CrtModel, CrtSpeaker},
    genesis_profile::{GenesisOutput, OutputProfile},
};

// Independent processing of any stereo signal.
let mut board = GenesisBoard::new(BoardModel::Model1Va2);
let mut tv = CrtSpeaker::new(CrtModel::Bedroom13Inch);
let stereo = board.process([0.2, -0.1], 48_000.0);
let mono = tv.process(stereo, 48_000.0);

// Optional convenience composition. No implicit extra ladder or PCM stage.
let mut output = GenesisOutput::new(OutputProfile::bedroom_1996());
let result = output.process([0.2, -0.1], 48_000.0);

// Or use a separate PCM effect on arbitrary input.
let mut dac = PcmDac::new(PcmMode::Pcm8 {
    rate_hz: 13_300.0, jitter: 0.18, ladder: true, prefilter: true,
});
let pcm = dac.process([0.2, -0.1], 48_000.0);
```

Every stage defaults to bypass (the native converter defaults to Linear9).
A bypassed host processor returns the input unchanged. Mode/rate changes
reset only the affected stage. No modification to `SynthRack` memory layout,
FM4 or CZ voices, sample assignments, lane pan or the master bus is included.

## Import the supplied source

The original archive was available as a local binary attachment, not as a
repository text blob. This PR commits the independent modules and a
deterministic importer; the large OPN2 source is not yet in the branch.
Run from this branch with the supplied ZIP:

```sh
python3 tools/import_ym2612_source.py /path/to/leviathan-ym2612-genesis-1996-patch.zip --repo . --check
python3 tools/import_ym2612_source.py /path/to/leviathan-ym2612-genesis-1996-patch.zip --repo .
cargo check -p leviathan-dsp --no-default-features
cargo test -p leviathan-dsp
```

The importer verifies archive and extracted source SHA-256, refuses to
overwrite an existing module, and never executes the archive's apply helper.
It extracts just the new OPN2 source, removes the bundled board/TV/host PCM
effect and fixed audio chain, exposes the per-slot output, implements the
`Opn2Source` trait and retains the standalone compact voice and register
PCM streamer. It preserves the upstream BSD notice and removes the unverified
sample-parity claim. It also avoids unsigned-to-signed timer narrowing,
premature compact resampler priming and invalid-velocity triggering.
The extracted 2,559-line module was generated and the import/check/refusal
paths were exercised against the exact archive in the working environment.
Rust compilation of the imported module and reference comparison remain gates.

After import:

```rust
use leviathan_dsp::{
    ym2612::{Ym2612Core, GENESIS_SAMPLE_RATE_HZ},
    opn2_source::Opn2Resampler,
    genesis_dac::NativeDac,
};
let mut chip = Ym2612Core::new();
let mut reconstruct = Opn2Resampler::new(NativeDac::NmosLadder, true);
// Write registers to chip independently of converter and output profiles.
let raw = reconstruct.next_frame(&mut chip, GENESIS_SAMPLE_RATE_HZ, 48_000.0);
```

The standalone native register PCM streamer retains the supplied nominal
NTSC driver clock; its jitter approximation is not a Z80/VDP emulator.
The source and converter must pass independent pinned ymfm differential
tests before claims of runtime parity. The provenance is the pinned
BSD-3-Clause ymfm revision 81aec25ccbb98f4873a255f7551ac4dadac59b4a
and the original analog effect prototype. No Sega ROMs are included.

## Next integration

Wire OPN2 as a distinct instrument or explicit FM backend choice, not an
override of every FM4 lane. Expose the native converter choice separately.
Route host PCM DAC, board and CRT as independently assignable processor nodes
in the existing rack, with preallocated host-owned state and explicit
bypass and routing order. Persist that graph in projects and apply the same
graph in live and WAV export. Do not create an implicit master mono path.
For full 1996 recreation use the convenience output preset plus explicitly
selected OPN2/NMOS source and optional PCM driver.
