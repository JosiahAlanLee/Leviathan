# Meters, probes and EQ

The mixer measures each lane after its insert, EQ, fader and pan. The FX tap is the shared echo/BEND return. AUX is the Patch Studio return after AUX gain. The master measures the final stereo mix, including optical audio in live playback. Monitor audition is excluded.

In Patch Studio, **+ Probe** adds a stereo input and output. The output carries the input's original signal. Select the node to edit its name and see its meters. A running app collects mixer readings while its Mixer is open and node readings while Patch Studio is open.

## Headless JSON

```sh
leviathan-app --render-wav session.leviathan.json master.wav --chain --probe probes.json
leviathan-app --probe probes.json session.leviathan.json --chain --probe-window beat
```

The second command renders the same signal path directly into the analyzers and writes only JSON. The default export selection is the current pattern. Both commands accept `--chain`, `--loops`, `--tail`, `--rate`, and `--end-fade`. Use `--probe-window bar` (default), `beat`, `pattern`, or `seconds:N` (at least 0.01 seconds).

The root contains `schema_version` (currently 1), `sample_rate`, `duration_seconds`, `window`, and `bands_hz`. Use `taps.master.overall` for the complete master measurement. Other keys under `taps` are `lane1` through `lane8`, `fx_return`, `aux_return`, and each user-named Probe. Duplicate and reserved names receive a `#<node-id>` suffix. `probe_nodes` maps each exported node key back to its ID and authored name.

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

Each reading also contains per-channel `rms_dbfs`, `vu_dbfs`, `fast_peak_dbfs`, `hold_dbfs`, `clipped`, `dc_offset`, and `crest_db`, plus stereo `correlation`, `momentary_lufs`, `short_term_lufs`, `lra_lu`, spectral `centroid_hz`, fractional `band_shares`, and `spectrum_dbfs` in `bands_hz` order. Stereo arrays are left then right. Silent dB values use −180. Loudness readings use null until enough signal is available. A window needs at least 400 ms for integrated loudness and three seconds for short-term loudness and LRA. The analyzer uses the BS.1770-4 stereo channel sum, K weighting, absolute and relative gates, and Annex 2 true-peak interpolation. Spectrum power is averaged across the two channels. [ITU-R BS.1770-4](https://www.itu.int/dms_pubrec/itu-r/rec/bs/R-REC-BS.1770-4-201510-S%21%21PDF-E.pdf)

## EQ and stems

Choose the master or tracker-selected lane in the Mixer. Enable EQ and adjust the six bands using the curve handles or the frequency, gain and Q fields. The HPF and LPF offer 12 or 24 dB/octave slopes. The project stores settings in `instruments.mixer_eq` with independent `master` and `lanes` entries. Missing settings bypass EQ. EQ frequencies and gains are available under Mixer and Master/BEND in the control-column target picker. `--inspect` shows the enabled EQs' saved response curves. The probe file's `eq_response_db` map gives the same saved curves at the render rate and uses the 31 spectrum band centres.

With `--stems`, the destination is a folder with the master, lane files, `fx_return.wav`, `aux_return.wav`, and `stems.json`. Legacy `bend.wav`, when present, duplicates the FX return. The manifest lists the master processing and describes why the exported tracks can differ from an exact master sum.

## Live snapshots

Set `LEVIATHAN_PROBE_OUT=/path/file.json` when launching the app with an audio output device. Every half second, the app writes a temporary file in the destination folder and renames it over the prior snapshot. The live schema has `schema_version`, `sample_rate`, `bands_hz`, `taps`, `probe_nodes` and `eq_response_db`. Each live tap is a reading directly under `taps`. Live readings show smoothed spectrum values and cumulative peaks and integrated loudness from the current measurement session. Transport Reset and project replacement start new measurements.
