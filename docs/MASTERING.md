# Mastering a stereo WAV

Bounce a finished stereo mix and write one spec per processing suggestion. Render both the master and a level-matched version to compare the move at a similar listening level.

```sh
leviathan-app --master mix.wav --master-spec docs/mastering/smile-softclip.json \
  --render-wav master.wav --float32 --stats-json master.json --match-loudness
```

The input must be a stereo RIFF/WAVE file at 44.1, 48, 88.2, 96, 176.4 or 192 kHz. The decoder accepts 16-, 24- and 32-bit PCM and 32- or 64-bit IEEE float, including standard WAVE_FORMAT_EXTENSIBLE subformats. Finite float samples above full scale are kept on input. Mastering uses the input rate and frame count. An explicit `--rate` must agree with the input. The WAV is 16-bit PCM by default. Use `--float32` for floating-point export and bit-exact bypass of a float32 input. PCM output is rounded and bounded to the PCM range.

The render uses bounded memory and temporary files in the output directory. The float scratch audio takes eight bytes per input frame. Final WAVs are bounded by RIFF's size limit. The DSP runs offline and introduces no leading delay or extra tail frames in the file.

| Spec | Starting point |
| --- | --- |
| [smile-softclip.json](mastering/smile-softclip.json) | Low and high shelves up, a broad mid dip, blended saturation, soft clipping and a final limiter |
| [transparent.json](mastering/transparent.json) | Limiter only |
| [bypass.json](mastering/bypass.json) | All stages off |

## Spec fields

Fields are case-sensitive. Omitted stages default to disabled, and omitted fields take the defaults below. Each stage has a Boolean `enabled` field. Disabled stages pass audio through bit for bit. Unknown fields and out-of-range values produce an error. Each range includes its endpoints.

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
| `enabled` | Boolean | `false` |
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
| Saturation | Shapes the stereo signal with a biased tanh curve at 16×. Bias adds even harmonics and a 5 Hz wet-path DC blocker removes the offset over time. Compensation fixes the wet curve's output span between −0.5 and +0.5 input, then Dry/Wet blends the result | Saturator Drive, DC, Output, Dry/Wet and transfer curve | Approximate. The bias is an asymmetry control, the output compensation uses a fixed reference and the oversampling filters and curve differ |
| Soft clipper | Blends two smooth curves at 16× toward a shared threshold. Both begin bending below that threshold. When both nonlinear stages are enabled they share the same upsampling and downsampling filters | Saturator Soft Clip and Drive/Output | Approximate. The control specifies the output asymptote, with a continuously adjustable onset shape |
| Stereo | Scales the side channel. Bass Mono uses an eighth-order Linkwitz–Riley split and sums both branches on the mid channel for matched phase with the retained high-passed side. At the crossover the retained side is 6 dB down. Unity width with Bass Mono off is exact | Utility Width, Bass Mono and Bass Mono Frequency | Width is a mid/side scaling here. Bass Mono is approximate because crossover order and phase behavior can differ |
| Limiter | Links both channels, with 5 ms lookahead, a smoothed attack and 4× BS.1770 true-peak detection. The detector aims 0.30 dB below the ceiling. The render rechecks the encoded result and applies an additional trim if required | Limiter Ceiling, Lookahead, Release and True Peak where available | Approximate. The reconstruction filter, time constants, headroom and offline ceiling recheck define this behavior |
| Output | Measures integrated loudness, adjusts gain into the limiter and measures the encoded render again | Utility Gain into Limiter, adjusted from an integrated loudness measurement | Manual correspondence. The gain search and loudness readout are offline |

## Loudness, ceiling and activity readings

`--stats-json` writes a schema-versioned JSON object. `schema_version` is 1. `sample_rate_hz`, `frames` and `encoding` identify the render. `input` measures the decoded input and `output` measures the encoded master. Each includes `integrated_lufs`, `lra_lu`, `true_peak_dbtp` and `plr_db` (true peak minus integrated LUFS). Integrated loudness uses BS.1770 K-weighting and gating. LRA uses gated 3-second windows. Unavailable loudness, range and PLR values are `null`. True peak includes the reconstruction at the boundaries of the file and uses −180 dBTP as the silence floor.

`compressor.mean_reduction_db` and `compressor.max_reduction_db` describe the gain envelope before makeup and mix. `limiter.mean_reduction_db` and `limiter.max_reduction_db` describe the limiter gain envelope. The limiter object also reports `enabled`, `ceiling_dbtp`, `ceiling_held` and any signed `safety_trim_db` applied after the limiter. The ceiling and its result are `null` when the limiter is off. An enabled limiter publishes a WAV only after the measured output meets the ceiling. True peak is estimated by 4× reconstruction.

`saturation` and `clipper` each report `working_fraction` (0 to 1) and `peak_reduction_db`. A frame counts as working when the wet curve reduces either oversampled channel by at least 0.1 dB relative to its linear reference. The peak value is the largest instantaneous reduction. Saturation uses the slope at zero after compensation and before dry/wet mix and DC filtering. Clipping uses unity gain as its reference.

`target_lufs` records the requested loudness, and `gain_into_limiter_db` records the applied gain. The solver tries up to eight measured input gains between −60 and +60 dB and keeps the closest reading it found. `target_reached` is true within 0.5 LU. A strong peak constraint, a very short file or gated silence can prevent reaching the target. `target_lufs` and `target_reached` are `null` when the target is off.

`--match-loudness` renders `OUT.matched.wav` with a separate gain after limiting and checks the encoded loudness against the input. It aims 0.05 LU below the input to provide margin. Available peak headroom may keep the matched file quieter. The input must have a measurable integrated loudness. `matched` contains the same level fields plus the signed `gain_db` applied to the master. A `null` gain represents a silent fallback if no safe measured gain is available. `matched` is `null` when the option is off.

The regression cases measure inter-sample peaks on a phase-offset 12 kHz tone in both WAV encodings, nonlinear aliases on a 9 kHz tone at 48 kHz, side-energy attenuation at 60 Hz with a 120 Hz crossover, and integrated loudness on a changing stereo signal. The alias check uses +24 dB saturation with bias and the clipper at −24 dBFS, and requires all measured alias components to sit at least 60 dB below the fundamental.
