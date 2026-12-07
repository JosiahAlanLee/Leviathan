# Meters, probes and EQ

The mixer measures each lane after its insert, high-pass, EQ, compressor, Drive, width, fader and pan. The FX tap is the shared echo/BEND return. AUX is the Patch Studio return after AUX gain. The master measures the final stereo mix, including optical audio in live playback. Monitor audition is excluded.

In Patch Studio, **+ Probe** adds a stereo input and output. The output carries the input's original signal. Select the node to edit its name and see its meters. A running app collects mixer readings while its Mixer is open and node readings while Patch Studio is open.

## Headless JSON

```sh
leviathan-app --render-wav session.leviathan.json master.wav --chain --probe probes.json
leviathan-app --probe probes.json session.leviathan.json --chain --probe-window beat
```

The second command renders the same signal path directly into the analyzers and writes only JSON. The default export selection is the current pattern. Both commands accept `--chain`, `--loops`, `--tail`, `--rate`, and `--end-fade`. Use `--probe-window bar` (default), `beat`, `pattern`, or `seconds:N` (at least 0.01 seconds).

The root contains `schema_version` (currently 2), `sample_rate`, `duration_seconds`, `window`, and `bands_hz`. Use `taps.master.overall` for the complete master measurement. Other keys under `taps` are `lane1` through `lane8`, `fx_return`, `aux_return`, and each user-named Probe. Lane numbers are zero-based in project files. Probe names follow the mixer labels, so project lane 0 appears as `lane1`. Duplicate and reserved names receive a `#<node-id>` suffix. `probe_nodes` maps each exported node key back to its ID and authored name.

Each `time_series` row contains `chain_index` (zero-based or null for a single pattern), `pattern` (zero-based project index), `bar` and `beat` (one-based in the pattern and bar, respectively), `start_seconds`, `duration_seconds`, `tail`, and a `taps` map. Musical windows restart at pattern boundaries. Fixed-duration windows round each absolute boundary to the nearest sample and report where they start. The release tail gets its own row.

```json
{
  "chain_index": 0,
  "pattern": 7,
  "bar": 2,
  "beat": 1,
  "start_seconds": 2.0,
  "duration_seconds": 2.0,
  "tail": false,
  "taps": {
    "master": {
      "peak_dbfs": [-5.1, -5.4],
      "true_peak_dbtp": [-4.9, -5.2],
      "integrated_lufs": -18.0
    }
  }
}
```

Each reading also contains per-channel `rms_dbfs`, `clipped`, `dc_offset`, and `crest_db`, plus stereo `correlation`, `lra_lu`, spectral `centroid_hz`, fractional `band_shares`, and `spectrum_dbfs` in `bands_hz` order. Stereo arrays are left then right. Silent dB values use −180. Integrated loudness needs at least 400 ms of window audio, and LRA needs three seconds.

`max_momentary_lufs`, `max_short_term_lufs`, and `max_vu_dbfs` report the highest rolling readings. In a time-series window they use the meter updates that land in that window, including the signal history before its start. The meter updates every 100 ms, and loudness is null until a complete 400 ms or three-second measurement is available, respectively. The offline schema omits the end-state fast peak and peak hold. `peak_dbfs` and `true_peak_dbtp` report the highest peaks across the whole interval. The analyzer uses BS.1770-4 K weighting, stereo summing, gating and Annex 2 true-peak interpolation. Spectrum power is averaged across the two channels. [ITU-R BS.1770-4](https://www.itu.int/dms_pubrec/itu-r/rec/bs/R-REC-BS.1770-4-201510-S%21%21PDF-E.pdf)

Each lane reading in the overall report and in each time window includes
`compressor_input.peak_dbfs` and `compressor_input.rms_dbfs`. They measure
the louder channel of the detector source on each sample, after the detector
high-pass and before fader, pan and lane scaling. In the project file,
`sidechain_from_lane` selects another lane by its zero-based index.
The compressor
compares that per-sample peak to `threshold_dbfs`. The reported peak is the
highest comparison level in the interval, and RMS summarizes the linked
detector over the whole interval. A disabled compressor reports −180 dBFS.
An enabled compressor also meters its detector with mix at zero.

`gain_reduction.mean_reduction_db` and `gain_reduction.max_reduction_db`
are the mean across samples and the largest compressor attenuation in the
interval, expressed as positive dB before makeup and mix. A bypassed
compressor reports zero. [Lane dynamics](LANE_DYNAMICS.md)

## Project diagnostics

`--validate project.leviathan.json` prints an `INFO` line per explicitly padded
control or automation array. `--validate ... --json` includes those entries in
`infos`, alongside `errors` and `warnings`. Unknown top-level project keys
appear as `unknown_top_level_key` warnings. Validation and inspection report
`sampler_window_tie` for adjacent VarSampler notes that tie and select different
windows. The warning includes a zero-based pattern index and one-based lane number,
and gives rows in tracker hexadecimal. Lower the first gate or enable Note Gates
to start the subsequent window.

The echo settings accept `instruments.echo.space_level` (0–4, default 1). It trims
the Space branch of `fx_return` after the tank. Use Master target
`{"master":{"parameter":2085}}` for automation. For ANS, `lamp_drive: 0` darkens the
lamp and `output_gain: 0` mutes the node's audio outputs independently. ANS
`output_gain` ranges from 0–2, defaults to 1 and uses Patch parameter 1023.

## EQ and stems

Choose the master or tracker-selected lane in the Mixer. Enable EQ and adjust the six bands using the curve handles or the frequency, gain and Q fields. The HPF and LPF offer 12 or 24 dB/octave slopes. The project stores settings in `instruments.mixer_eq` with independent `master` and `lanes` entries. Missing settings bypass EQ. EQ frequencies and gains are available under Mixer and Master/BEND in the control-column target picker. `--inspect` shows the enabled EQs' saved response curves. The probe file's `eq_response_db` map gives the same saved curves at the render rate and uses the 31 spectrum band centres.

With `--stems`, the destination is a folder with the master, lane files, `fx_return.wav`, `aux_return.wav`, and `stems.json`. A WAV filename produces `--stems needs an output folder, got out.wav`. Use `--help` to display the usage summary. Legacy `bend.wav`, when present, duplicates the FX return. The manifest lists the master processing and describes why the exported tracks can differ from an exact master sum.

## Live snapshots

Set `LEVIATHAN_PROBE_OUT=/path/file.json` when launching the app with an audio output device. Every half second, the app writes a temporary file in the destination folder and renames it over the prior snapshot. The live schema remains at version 1 and has `schema_version`, `sample_rate`, `bands_hz`, `taps`, `probe_nodes` and `eq_response_db`. Each live tap is a reading directly under `taps`. Live readings show smoothed spectrum values and cumulative peaks and integrated loudness from the current measurement session. Transport Reset and project replacement start new measurements.

## Drive and Patch Studio

The lane Drive follows the compressor and feeds the width stage. Master Drive follows master EQ and feeds the final DC blocker and limiter. Echo feedback Drive shapes the feedback before it is written to the delay. Mix starts at zero and preserves the input sample bits. Active dry/wet mixing aligns the two paths at 16 samples for 2× and 24 samples for 4×. Crush reduces both bit depth and sample rate at the host rate, with deliberate aliasing. The default tone rolls off the wet high end. Auto gain tracks pre- and post-drive stereo RMS. The Drive module's CV input adds 3.6 dB/V to the set drive, within 0–36 dB.

Projects store lane, master and echo Drive in `instruments.mixer_drive`. For score control targets, `0x860`–`0x862` address drive in dB, mix and tone in the Mixer, Master and Patch domains. The Master domain also offers `0x870`–`0x872` for the echo's feedback Drive.

Each Patch Studio lane return has an Auto, Sum or Replace mode. Auto replaces when that lane's audio feeds a node or is wired directly back to its own return. Otherwise it adds the return to the tracker voice. The mode is saved in `instruments.patch_studio.lane_return_modes`. The VCA has an off setting at −60 dB and accepts 0–10 V gain CV with a linear or exponential response. The four-input stereo Mixer has unity at level 1 and centre pan.

Séance's Freeze gate captures the post-expander spectrum at the next FFT hop. The saved active Freeze flag waits through leading silence before taking its initial capture. A connected gate supplies the freeze state in place of the saved flag, and a score Freeze target can override either. The released spectrum blends back to live over `release_ms`, default 50 ms, in addition to the STFT's normal latency. Séance's Patch targets are Freeze at `0x880`, dry/wet mix at `0x881`, and normalized slot amounts at `0x882`–`0x885`. Freeze switches at 0.5. Slot amounts adjust Freeze drift, Scramble diffusion, Cross depth, Wipe position, or Bridge threshold, depending on the slot type.

[Drive and Séance demo](../examples/drive-seance-demo.leviathan.json) uses lane 4 as a gate for the second half of bar 1. Lane 3 supplies the sound to capture. On the AUX, the Mixer blends Séance with a VCA-trimmed membrane. Lane 2 adds a Driven copy of the trimmed membrane to its tracker voice in Sum mode.
