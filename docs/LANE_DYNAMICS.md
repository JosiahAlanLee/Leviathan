# Lane dynamics

Open **Dynamics** on a mixer strip to set its high-pass, compressor and
stereo width. Each starts off. The strip runs the stereo insert, high-pass,
EQ, compressor, Drive, width, fader and pan, then feeds the sends. A stage
that is off passes the sample through bit for bit. The lane high-pass
changes phase around its cutoff. Mono bass changes only the side channel's
phase.

During playback, changes to the lane high-pass cutoff and slope, the
compressor's detector high-pass cutoff, makeup and mix, and the stereo width
and mono-bass crossover ramp over 5 ms. Stage switches, the Mono bass switch,
and detector source changes take effect immediately.

The high-pass takes out low frequencies before they reach the compressor.
Use 12 dB/octave for a gentler cut and 24 dB/octave for a steeper cut.
The lane high-pass now uses a state-variable filter. Its frequency response
matches the previous filter, with rounding differences in rendered samples.
A comparison at 30 Hz found differences of up to about 1.5 × 10⁻⁸ in
float32 sample values.

The compressor turns down both channels together when the louder detector
channel crosses the threshold. Set the ratio for how much it turns down,
and increase the knee to soften the threshold. Attack and release set how
fast the reduction rises and falls. Makeup raises or lowers the compressed
signal, and Mix blends it with the input.

**Self** uses the lane's own audio after its EQ. Pick **Lane 1** through
**Lane 8** to duck from another lane. Project files store the source in
`sidechain_from_lane` using a zero-based index. Mixer **Lane 1** is project
lane 0. Clips and instrument lanes can
trigger and receive sidechain compression. The detector hears the source
lane after its insert, high-pass and EQ, before compressor, Drive, width,
fader, pan and lane scaling.
The detector still hears the lane when it is muted, unsoloed or faded down.
This lets a kick drive a bass compressor even if the kick is absent from the
audible mix. The detector high-pass filters what the compressor hears.
Set it to 0 Hz for a full-range detector. The compressor compares the
louder filtered detector channel on each sample to `threshold_dbfs`.
Use `compressor_input.peak_dbfs` on the compressed lane's probe report
to see the highest level compared to the threshold in that interval.
`compressor_input.rms_dbfs` summarizes the same detector over the interval.

Width adjusts the difference between the two stereo channels. At 0% the lane
is mono. At 100% it keeps the original width, and at 200% it doubles the
difference. **Mono bass** high-passes the difference between left and right
at 48 dB per octave. Side level is 6 dB down at the crossover. The average
of left and right passes directly through, so a mono signal keeps its level
and timing. With Mono bass off, 100% width passes input through bit for bit.

The stages work in playback and WAV renders, including stems. Heavy score
export requires the stages to be off. See the [project fields](WRITING_PROJECTS.md#lane-dynamics)
and [gain-reduction readings](PROBES.md#headless-json).

See [Mix buses and FX returns](MIX_BUSES.md) for shared inserts, sends, return solo and group stems.
