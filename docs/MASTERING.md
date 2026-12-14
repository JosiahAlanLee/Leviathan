# Mastering a stereo WAV

Bounce a finished stereo mix and write one spec per processing suggestion. Render both the master and a level-matched version to compare the move at a similar listening level.

```sh
leviathan-app --master mix.wav --master-spec docs/mastering/smile-softclip.json \
  --render-wav master.wav --float32 --stats-json master.json --match-loudness
```

The input must be a stereo RIFF/WAVE file at 44.1, 48, 88.2, 96, 176.4 or 192 kHz. The decoder accepts 16-, 24- and 32-bit PCM and 32- or 64-bit IEEE float, including standard WAVE_FORMAT_EXTENSIBLE subformats. Finite float samples above full scale are kept on input. Mastering uses the input rate and frame count. An explicit `--rate` must agree with the input. The WAV is 16-bit PCM by default. Use `--float32` for floating-point export and bit-exact bypass of a float32 input. Use `--pcm24` for a packed 24-bit WAV. Mastered PCM16 and PCM24 outputs use deterministic TPDF dither at the selected bit depth before rounding and bounding to the PCM range. Plain project renders and stems use rounding without dither.

For a 24-bit delivery master, open **Mastering → Stereo WAV master**, load [Exchange](mastering/exchange.json), select **24-bit PCM (dithered)** and render. For project mastering, enable the chain and select **24-bit PCM** in Export. The equivalent standalone command is

```sh
leviathan-app --master mix.wav --master-spec docs/mastering/exchange.json --render-wav delivery.wav --pcm24 --stats-json delivery.json
```

Exchange takes its 23 Hz high-pass, 19.2 kHz low-pass and 95 ms release from the Sounding Line session. It uses Leviathan’s true-peak limiter at −1.55 dBTP and leaves trim at unity. Set trim for the source. This starting point omits the external bus effects, fades and resampling chain.

The render streams in bounded memory and uses temporary files in the output directory. Each float scratch stream takes eight bytes per input frame. Saturation uses an extra stream for its level measurement. Temporary files are removed at the end of a render or on a handled error. Final WAVs are bounded by RIFF's size limit. The DSP runs offline and introduces no leading delay or extra tail frames in the file.

| Spec | Starting point |
| --- | --- |
| [smile-softclip.json](mastering/smile-softclip.json) | Low and high shelves up, a broad mid dip, blended saturation, soft clipping and a final limiter |
| [transparent.json](mastering/transparent.json) | Limiter only |
| [bypass.json](mastering/bypass.json) | All stages off |

## Desktop mastering workspace

On Linux, macOS and Windows, click **Mastering…** in the main toolbar. The workspace has two modes:

- **Project master:** enable/disable the project's optional mastering block and edit every stage (trim, eight EQ bands, compressor, saturation, clipper, stereo width/mono bass, true-peak limiter and target loudness). **Save Project** persists the same top-level `mastering` object used by CLI exports. Live playback, probes and stem exports (including the bundled `master.wav`) remain **pre-mastering**; ordinary stereo WAV export applies the project chain.
- **Stereo WAV master:** choose an existing stereo input WAV, output WAV and stats JSON path, then edit the same parameters and render offline on a worker thread. Choose dithered PCM16, dithered PCM24 or float32 and optionally create a loudness-matched `OUT.matched.wav` comparison. The report includes input/output integrated LUFS, loudness range, true peak, clipping, PLR, processing activity, limiter ceiling verification and comparison measurements.

In either mode, **Load** and **Save** read/write the strict JSON spec used by `--master-spec`. Desktop rendering uses the **current in-memory settings**, even when they have not been saved to a spec file, and executes the same validation, DSP and atomic publication code as the CLI. Save Project separately to retain changes in the current session.

For a standalone master, **Original**, **Master** and **Matched A/B** audition the same selected position through the native stereo callback. Each preview is limited to 20 seconds of decoded audio; the playback monitor gain is the same across choices and is never included in the rendered files. Pause tracker transport during comparison to avoid simultaneous playback. A failed loudness target or matched copy causes the export to fail rather than publishing a partial master.

The mastering workspace is desktop-only. It does not replace or alter Android's existing export interface.

## Spec fields

Fields are case-sensitive. A stage object enables the stage unless it contains `"enabled": false`. An omitted stage is disabled. This rule also applies to the named EQ band objects. Disabled stages pass samples through bit for bit before WAV encoding. Omitted controls take the defaults below. Unknown fields and out-of-range values produce an error. Each range includes its endpoints.

| Stage | Field | Unit and range | Default |
| --- | --- | --- | --- |
| `trim` | `gain_db` | −60 to +24 dB | 0 |
| `eq` | `high_pass`, `low_shelf`, `peak_1`, `peak_2`, `peak_3`, `peak_4`, `high_shelf`, `low_pass` | One band object per named position, described below, or `null` | `null` |
| `compressor` | `threshold_dbfs` | −60 to 0 dBFS | −12 |
| | `ratio` | 1 to 20 (input dB per output dB above the knee) | 2 |
| | `knee_db` | 0 to 24 dB around the threshold | 6 |
| | `attack_ms` | 0.1 to 300 ms | 15 |
| | `release_ms` | 5 to 2000 ms | 120 |
| | `sidechain_hpf_hz` | 0 to 500 Hz, with 0 disabling the detector filter | 80 |
| | `makeup_db` | −24 to +24 dB on the wet path | 0 |
| | `mix` | 0 to 1, dry to wet | 1 |
| `saturation` | `drive_db` | 0 to 24 dB into the shaper | 4 |
| | `bias` | −1 to +1, with 0 symmetric | 0 |
| | `mix` | 0 to 1, dry to wet | 1 |
| `clipper` | `threshold_dbfs` | −24 to 0 dBFS, the shaper's asymptote | −1 |
| | `softness` | 0 to 1, firmer to rounder curve | 0.5 |
| `stereo` | `width_pct` | 0 to 200 percent of the side level | 100 |
| | `bass_mono` | Boolean | `false` |
| | `crossover_hz` | 20 to 500 Hz | 120 |
| `limiter` | `ceiling_dbtp` | −24 to 0 dBTP | −1 |
| | `release_ms` | 5 to 2000 ms | 100 |
| `output` | `target_lufs` | −40 to −5 LUFS or `null` | `null` |

Each EQ band object has these fields.

| Field | Unit and range | Default |
| --- | --- | --- |
| `enabled` | Boolean | `true` when the band object is present |
| `hz` | 10 to 22000 Hz, with the filter frequency bounded to 49% of the sample rate | 1000 |
| `gain_db` | −24 to +24 dB. Gain on the pass band for cuts | 0 |
| `q` | 0.25 to 8, dimensionless | 0.707107 |
| `steep` | Boolean. Adds a second section to the high-pass or low-pass filter. | `false` |

## What the stages do

The table is in processing order. The target loudness stage computes a gain that feeds the limiter. Use the Ableton controls for roughly corresponding moves. Device curves, detector timing and gain laws differ where indicated.

| Stage | Operation | Nearest Ableton stock device and controls | Correspondence |
| --- | --- | --- | --- |
| Trim | Applies the same gain to both channels | Utility Gain | Both apply a channel-linked gain in dB |
| EQ | Runs eight named bands through two instances of the native parametric EQ, with shelves, four bells and optional cuts | EQ Eight frequency, gain, Q and filter type | Approximate. The mastering bands have fixed types and the cut slopes and shelf response use the native EQ design |
| Glue compressor | Links both channels to the louder filtered detector, smooths gain in dB and blends the makeup-adjusted wet signal with dry | Glue Compressor Threshold, Ratio, Attack, Release, Makeup, Dry/Wet and sidechain EQ | Approximate. This peak detector has a continuously adjustable knee and one-pole sidechain high-pass. The gain envelope and time controls follow this implementation |
| Saturation | Shapes the stereo signal with a biased tanh curve at 16×. Bias adds even harmonics and a 5 Hz wet-path DC blocker removes the offset over time. The curve has unity gain at zero. Dry/Wet blends the result. An offline measurement then matches the blended stage to its input level before clipping | Saturator Drive, DC, Output, Dry/Wet and transfer curve | Approximate. The bias is an asymmetry control, the level compensation uses the actual programme and the oversampling filters and curve differ |
| Soft clipper | Blends two smooth curves at 16× toward a shared threshold. A 0.1 dB reduction starts about 14.7 dB below the threshold at softness 0 and 16.3 dB below it at softness 1. A sample at the threshold is reduced by 2.4 to 3.0 dB | Saturator Soft Clip and Drive/Output | Approximate. The control specifies the output asymptote, with a continuously adjustable onset shape |
| Stereo | Scales the side channel. Bass Mono high-passes the side at 48 dB per octave and leaves the mid unchanged. Side level is 6 dB down at the crossover. Unity width with Bass Mono off is exact | Utility Width, Bass Mono and Bass Mono Frequency | Width is a mid/side scaling here. Bass Mono is approximate because crossover order and phase behavior can differ |
| Limiter | Links both channels, with 5 ms lookahead, a smoothed attack and 4× BS.1770 true-peak detection. The detector aims 0.30 dB below the ceiling. The render rechecks the encoded result and applies an additional trim if required | Limiter Ceiling, Lookahead, Release and True Peak where available | Approximate. The reconstruction filter, time constants, headroom and offline ceiling recheck define this behavior |
| Output | Measures integrated loudness, adjusts gain into the limiter and measures the encoded render again | Utility Gain into Limiter, adjusted from an integrated loudness measurement | Manual correspondence. The gain search and loudness readout are offline |

## Loudness, ceiling and activity readings

`--stats-json` writes a schema-versioned JSON object. `schema_version` is 1. `sample_rate_hz`, `frames` and `encoding` identify the render. `input` measures the decoded input and `output` measures the encoded master. Each includes `integrated_lufs`, `lra_lu`, `true_peak_dbtp`, `plr_db` (true peak minus integrated LUFS) and `clipped`. Output clipping accounts for the level before the encoder bounds samples. The input flag detects decoded samples above full scale. Integrated loudness uses BS.1770 K-weighting and gating. LRA uses gated 3-second windows. Unavailable loudness, range and PLR values are `null`. True peak includes the reconstruction at the boundaries of the file and uses −180 dBTP as the silence floor.

`compressor.mean_reduction_db` and `compressor.max_reduction_db` describe the gain envelope before makeup and mix. `limiter.mean_reduction_db` and `limiter.max_reduction_db` describe the limiter gain envelope. The limiter object also reports `enabled`, `ceiling_dbtp`, `ceiling_held` and any signed `safety_trim_db` applied after the limiter. The ceiling and its result are `null` when the limiter is off. An enabled limiter publishes a WAV only after the measured output meets the ceiling. True peak is estimated by 4× reconstruction.

`saturation` and `clipper` each report `working_fraction` (0 to 1) and `peak_reduction_db`. A frame counts as working when the wet curve reduces either oversampled channel by at least 0.1 dB relative to its linear reference. The peak value is the largest instantaneous reduction. Saturation uses the unity slope at zero before dry/wet mix, DC filtering and programme compensation. Its `compensation_db` gives the gain applied to the saturation stage output. The stage uses integrated loudness when measurable and RMS otherwise. Clipping uses unity gain as its reference.

A non-null `output.target_lufs` requires an enabled limiter. `target_lufs` records the active setting and `gain_into_limiter_db` records the gain applied by the solver. It tries up to twelve measured gains between −60 and **+12 dB** into the limiter. A successful targeted export is within 0.5 LU, holds the requested ceiling, and avoids clipping. An unreachable target produces an error with the best measured loudness, and the master WAV is left unpublished. Audible levels near the loudness gate, short files and strong peak constraints can all make a target unreachable. `target_lufs` and `target_reached` are `null` when the target is off.

`--match-loudness` reads back the encoded master and applies a single gain before encoding `OUT.matched.wav` in the selected format. It aims 0.05 LU below the input and verifies the actual samples written. Both integrated loudness and true peak must be at or below the input's values. The matched file also observes the limiter ceiling when enabled, and otherwise stays at or below 0 dBTP. Available peak headroom may keep it quieter. If input or master loudness is unavailable or no measurable comparison satisfies the limits, the export fails before publishing its WAVs. `matched` contains the comparison levels plus the signed `gain_db`, or is `null` when the option is off.

## Mastering inside a project

A project can include a top-level `mastering` object with the same fields as a standalone spec. For example:

```json
{
  "mastering": {
    "limiter": { "ceiling_dbtp": -1, "release_ms": 120 },
    "output": { "target_lufs": -14 }
  }
}
```

Use the usual project render command, for example `leviathan-app --render-wav session.leviathan.json master.wav --chain --float32`. The chain processes the stereo result after the master bus and export fade, at the export rate. With the block absent the ordinary WAV path is byte-identical. Stem exports, including their bundled `master.wav`, and project mix probes measure the pre-mastering mix. Project files keep the block when opened and saved. Live playback uses the project mix.

## Measured behavior

The regression cases measure inter-sample peaks on a phase-offset 12 kHz tone in both WAV encodings, nonlinear aliases on a roughly 9 kHz tone at 48 kHz, side-energy attenuation at 60 Hz with a 120 Hz crossover, and integrated loudness on a changing stereo signal. The alias check uses +24 dB saturation with bias and the clipper at −24 dBFS, and requires all measured alias components to sit at least 60 dB below the fundamental.

| Case | Result |
| --- | --- |
| All stages disabled, float32 | Bit-for-bit equality |
| Stereo width at 100% with Bass Mono off | Exact unity |
| 60 Hz side energy with Bass Mono at 120 Hz | −48.20 dB relative to input |
| Mono input at 30, 50 and 120 Hz with Bass Mono at 120 Hz | Sample-for-sample equality at 100% width |
| Limiter, phase-offset 12 kHz tone | +1.297 dBTP input, −1.300 dBTP output in float32 and PCM16 against a −1.000 dBTP ceiling |
| 9014.65 Hz tone at 48 kHz, +24 dB saturation with bias | Strongest alias −85.09 dBc at 20956.05 Hz |
| Same tone, clipper with a −24 dBFS threshold | Strongest alias −85.07 dBc at 20956.05 Hz |
| Small signal and changing stereo programme, saturation at 0, 4, 12 and 24 dB drive | Loudness change under 0.001 LU for both signals |
| Integrated target of −14.000 LUFS on changing stereo signal | −14.072 LUFS, 0.072 LU below target |
| 44.1 kHz PCM16 comparison of a master that clipped during encoding | Input −1.853 LUFS and −1.505 dBTP. Matched copy −1.903 LUFS and −3.292 dBTP, retaining the master’s clipped waveform after scaling |
