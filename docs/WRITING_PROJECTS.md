# Writing projects as an agent

Start from a saved project or an [example](../examples). Use `--catalog --section controls`
for parameter IDs and ranges, `--catalog --section patch` for every Patch Studio
module's saved settings and ports, `--validate` for input diagnostics, and
`--inspect project.leviathan.json --summary` for the saved setup and warnings.

```sh
leviathan-app --validate project.leviathan.json
leviathan-app --render-wav project.leviathan.json mix.wav --chain --probe mix.json
leviathan-app --probe beats.json project.leviathan.json --chain --probe-window beat
```

Lane numbers are zero-based in project files. Probe names `lane1` through
`lane8` follow the mixer labels, so project lane 0 is `lane1` in a probe report.
Compare RMS, peak and spectrum in the same timed windows before and after a
change. Use `fx_return` for echo and BEND, `aux_return` for Patch Studio AUX, and
`master` for the final mix.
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
  each padded array and warns about unknown top-level keys. With `--stems`,
  give the CLI a folder path.


## Lane dynamics

Set the optional top-level `lane_dynamics` array in lane order. Supply all
eight entries, using `{}` for default lanes. Six entries are also accepted
and the last two lanes take their defaults. A stage object enables the stage
unless it contains `"enabled": false`. Omit the stage to leave it off.
The example uses project lane 0's kick to duck lane 1 and narrow its bass
around and below 120 Hz.

```json
{
  "lane_dynamics": [
    {},
    {
      "sidechain_from_lane": 0,
      "high_pass": {"frequency_hz": 35, "slope_db_per_octave": 24},
      "compressor": {
        "threshold_dbfs": -18,
        "ratio": 4,
        "knee_db": 3,
        "attack_ms": 2,
        "release_ms": 90,
        "sidechain_hpf_hz": 0,
        "makeup_db": 0,
        "mix": 1
      },
      "width": {"width_pct": 110, "bass_mono": true, "crossover_hz": 120}
    },
    {}, {}, {}, {}, {}, {}
  ]
}
```

| Field | Range | Default |
| --- | --- | --- |
| `sidechain_from_lane` | Another project lane number from 0–7, or `null` for self | `null` |
| `high_pass.frequency_hz` | 10–22,000 Hz, capped below Nyquist at the render rate | 30 |
| `high_pass.slope_db_per_octave` | 12 or 24 dB/octave | 12 |
| `compressor.threshold_dbfs` | −60 to 0 dBFS | −12 |
| `compressor.ratio` | 1–20 | 2 |
| `compressor.knee_db` | 0–24 dB | 6 |
| `compressor.attack_ms` | 0.1–300 ms | 15 |
| `compressor.release_ms` | 5–2,000 ms | 120 |
| `compressor.sidechain_hpf_hz` | 0–500 Hz | 80 |
| `compressor.makeup_db` | −24 to 24 dB | 0 |
| `compressor.mix` | 0–1 | 1 |
| `width.width_pct` | 0–200% | 100 |
| `width.bass_mono` | Boolean | false |
| `width.crossover_hz` | 20–500 Hz | 120 |

Use the compressed lane's `compressor_input.peak_dbfs` in the probe report
to set `threshold_dbfs`. The threshold is compared to the louder detector
channel on each sample after the detector high-pass, before fader, pan and
lane scaling. The probe peak is the highest of those comparisons in the
window. `compressor_input.rms_dbfs` describes the typical detector level.

[Signal order and detector routing](LANE_DYNAMICS.md)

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

## Chain passes and fills

An integer entry plays once. Object entries can add optional settings. This [example](../examples/chain-fills.leviathan.json) plays P00 eight times in two slots.

```json
{
  "chain": [
    {"pattern": 0, "repeats": 4, "fill_last": true},
    {"pattern": 0, "repeats": 4, "fill_every": 2, "mute_mask": 8}
  ]
}
```

`repeats` is the total number of passes (1–16, default 1). `fill_every` is zero (off) or an interval up to the pass count. `fill_last` defaults to false. Either condition activates `WhenFill` notes and suppresses `WhenNoFill` notes. Probability and other step conditions still apply. The 64-entry limit permits up to 1,024 passes. Older readers may ignore the new fields.

CLI inspection reports the original pattern references, per-entry `chain_settings` and total `chain_passes`. Probe windows report one-based `chain_pass` (zero in pattern mode) and `auto_fill`. WAV and Heavy include every pass. Heavy keeps the live FILL switch on unscheduled passes. Chain MIDI export prints the pass sequence with fill choices, mutes and transposition (clamped to MIDI 0–127). Single-pattern MIDI export retains its raw grid behavior. Expanded MIDI files can exceed the 64-entry reimport limit.
