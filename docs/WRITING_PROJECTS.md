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
