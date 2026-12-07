# Lane dynamics

Open **Dynamics** on a mixer strip to set its high-pass, compressor and
stereo width. Each starts off. The strip runs the stereo insert, high-pass,
EQ, compressor, Drive, width, fader and pan, then feeds the sends. A stage
that is off passes the sample through bit for bit. These three stages add
no sample delay. The high-pass and bass crossover change phase around their
cutoffs.

The high-pass takes out low frequencies before they reach the compressor.
Use 12 dB/octave for a gentler cut and 24 dB/octave for a steeper cut.

The compressor turns down both channels together when the louder detector
channel crosses the threshold. Set the ratio for how much it turns down,
and increase the knee to soften the threshold. Attack and release set how
fast the reduction rises and falls. Makeup raises or lowers the compressed
signal, and Mix blends it with the input.

**Self** uses the lane's own audio after its EQ. Pick **Lane 1** through
**Lane 8** to duck from another lane. The detector hears that lane after its
insert, high-pass and EQ, before its compressor, Drive, width, fader and pan.
The detector still hears the lane when it is muted, unsoloed or faded down.
This lets a kick drive a bass compressor even if the kick is absent from the
audible mix. The detector high-pass filters what the compressor hears.
Set it to 0 Hz for a full-range detector.

Width adjusts the difference between the two stereo channels. At 0% the lane
is mono. At 100% it keeps the original width, and at 200% it doubles the
difference. **Mono bass** removes that difference below the chosen crossover
while keeping the bass shared by the two channels. The crossover rolls off
gradually and applies the same phase response to the kept middle and side
signals. With Mono bass off, 100% width passes input through bit for bit.

The stages work in playback and WAV renders, including stems. Heavy score
export requires the stages to be off. See the [project fields](WRITING_PROJECTS.md#lane-dynamics)
and [gain-reduction readings](PROBES.md#headless-json).
