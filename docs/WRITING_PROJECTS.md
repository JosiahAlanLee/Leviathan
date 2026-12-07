# Writing projects as an agent

Start from a saved project or an [example](../examples). Use `--catalog --section controls`
for parameter IDs and ranges, `--validate` for input diagnostics, and
`--inspect project.leviathan.json --summary` for the saved setup and warnings.

```sh
leviathan-app --validate project.leviathan.json
leviathan-app --render-wav project.leviathan.json mix.wav --chain --probe mix.json
leviathan-app --probe beats.json project.leviathan.json --chain --probe-window beat
```

Compare RMS, peak and spectrum in the same timed windows before and after a
change. Use `lane1` through `lane8` for individual tracks, `fx_return` for echo
and BEND, `aux_return` for Patch Studio AUX, and `master` for the final mix.
[Probe JSON and stems](PROBES.md#headless-json)

- Set `instruments.echo.space_level` to trim the BEND return. The default is 1
  and the range is 0–4. The Master target is `0x825` (2085).
- Use `instruments.lane_sweeps` for transport-locked cutoff and level movement.
  Use an `lfo` cell for a modulation started by a score event, with a fractional
  period in beats and an explicit centre, depth, phase and shape.
  [Project field examples](score-controls.md#tempo-modulation-json)
- ANS `lamp_drive` reaches silence at 0. The node's `params.output_gain`
  defaults to 1. It ranges from 0–2 and uses Patch target `0x3FF` (1023).
  FM Percussion Punch 0 removes the click and pitch chirp. VarSampler and
  SubBass cutoff 0 reaches about 20 Hz.
- Add a wet-only triplet send in Patch Studio with `{"type":"delay","params":{"beats":0.333333333,"tone":0.3}}`.
  Patch control IDs are `0x890` beats, `0x891` ms, `0x892` feedback, `0x893` tone,
  `0x894` low cut in Hz, and `0x895` mix. [Delay example](../examples/delay-triplets-demo.leviathan.json)
- Keep the Patch Studio lane return on `auto` for normal use. A lane whose audio
  feeds its own patch path is replaced by the return. Otherwise Auto sums the
  return and tracker audio. `sum` and `replace` select that behavior explicitly.
- Consecutive sampler-window notes can tie when the preceding gate is 1.0.
  To start each slice, leave a gate gap or enable Note Gates to retrigger held
  notes. `--validate` and `--inspect` warn about different windows on such ties.
- Short automation and control arrays are padded on load. `--validate` reports
  each padded array. With `--stems`, give the CLI a folder path.

## Mastering the project render

Add an optional top-level `mastering` object to apply an offline chain after the master bus in `--render-wav`. It uses the same fields and ranges as the [mastering spec](MASTERING.md). For example, `"mastering": {"limiter": {"ceiling_dbtp": -1}, "output": {"target_lufs": -14}}` enables the limiter and targets −14 LUFS. Each present stage is enabled by default. Leave the block out to use the standard project render. Stems, the master included in a stem bundle, and project mix probes use the pre-mastering mix.

## Clip lanes

Set `instruments.clip_lanes.lanes` to a list of objects with a zero-based
`lane` and a `clips` array. Each clip has a `path` relative to the project
file, optional `loop_bars` for a four-beat-bar loop, and optional `bpm` for
tempo warnings. Omit `loop_bars` for a one-shot. On that lane an active pitched
note's `midi` field selects the zero-based clip index.

Use `lock.values` slots 0–3 for start offset in beats, linear gain, fade-in
milliseconds, and fade-out milliseconds. Set the corresponding bits in
`lock.mask`. For example, this lock enters a clip two bars in at 80% gain,
with a 10 ms fade-in and 100 ms fade-out.

```json
{"machine":-1,"mask":15,"values":[8,0.8,10,100,0,0,0,0]}
```

Clips keep playing across blank rows, pattern repeats, and chain steps.
Returning to the same pattern row leaves its still-playing clip running.
Place a note for the same clip on a different row or pattern to retrigger
it with a 5 ms crossfade. Different clips can overlap. Loops follow the song's
bar timing. The default fade-in and fade-out are each 5 ms.

An active AIR row sends note-off to every clip on that lane. A chain entry's
`mute_mask` fades out current clips and blocks new triggers on those lanes.
Set a clip note's gain lock to 0 to stop only that clip. Use a fresh trigger
after a stop or mute to play the clip again.

WAV export keeps the requested duration. Loops fade out at the start of the
export tail and one-shots play into it. A clip project fades to silence over
the last 5 ms of the export, or the longer time set by the end-fade option.

Clip lanes support native WAV export, stems, and probes. Set
`instruments.clip_lanes.memory_budget_bytes` to override the 4 GiB decoded
audio limit. The [clip lane guide](CLIP_LANES.md) covers overlap, retriggers,
and the [example project](clip-lanes-example.leviathan.json).
