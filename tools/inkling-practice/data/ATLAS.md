# Leviathan knob atlas

What each parameter does to the sound, measured on 32 machines (256 parameters). Each parameter was swept from 0 to 1 in 9 steps in six contexts (three note patterns with the other parameters at their defaults, three with them at random values), and each render measured. An effect is listed only when the change from 0 to 1 is big enough, at least 3 in 4 contexts agree on its direction, and the sweep moves that way most of the time. Amounts are the mean change from 0 to 1.

57 parameters showed no measurable effect in these contexts; 0 renders failed.

**Read with care.** "In these contexts" means plain notes on one lane, the sampler in its default window, nothing locked or automated. A knob that does nothing here may work in another setting (a sampler window, a second voice). Of the 57 knobs with no measured effect, 33 leave the rendered file byte-identical at 0 and at 1: 19 unused "Aux" slots, all 8 of fm4's (in a default project fm4 runs on Leviathan's native FM chip, whose sound comes from a chip patch, not from these knobs), five of the sampler's (ChipClk, LpStart, LpWindow, LpScan, Mode/Bit) and SID's Ring. The other 24 change the file, but by less than the steps used here, or in ways not measured (pitch, modulation rate, beating).


## Acid Lead (acid)

- **Decay** (default 0.35): longer sustain (+0.75), louder (+10.0 dB), less peaky (-9.7 dB), more onsets (+1.1 /s), more tonal (-0.58)
- **Drive** (default 0.5): louder (+4.6 dB), darker (-0.5 oct), less peaky (-2.3 dB); moves low_end, highs differently in different contexts
- **Cutoff** (default 0.5): noisier (+1.89), brighter (+0.7 oct), more highs (+0.09); moves onsets differently in different contexts
- **Resonance** (default 0.5): brighter (+0.9 oct), more highs (+0.12), more peaky (+3.2 dB)
- **Aux 4** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 5** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 6** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 7** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1

## Noise Wash (air)

- **Decay** (default 0.35): longer sustain (+0.75), louder (+10.5 dB), less peaky (-9.2 dB), more highs (+0.04)
- **Level** (default 0.5): louder (+13.1 dB)
- **Cutoff** (default 0.5): more highs (+0.68), brighter (+2.3 oct), noisier (+1.34), louder (+7.7 dB), less peaky (-3.4 dB), less low end (-0.10)
- **Resonance** (default 0.5): more highs (+0.17), louder (+3.7 dB), brighter (+0.3 oct)
- **Aux 4** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 5** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 6** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 7** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1

## Analog Drum (anadrum)

- **Tune** (default 0.5): less low end (-0.65), brighter (+1.1 oct); changes noisiness but not in one direction; moves highs differently in different contexts
- **Sweep** (default 0.5): moves highs differently in different contexts
- **Decay** (default 0.35): longer sustain (+0.78), louder (+12.9 dB), less peaky (-12.7 dB); moves brightness, highs differently in different contexts
- **Noise** (default 0.25): brighter (+3.5 oct), more highs (+0.33), noisier (+1.60); moves low_end differently in different contexts
- **Drive** (default 0.25): louder (+10.8 dB), less peaky (-8.7 dB), longer sustain (+0.08); moves highs differently in different contexts
- **Tone** (default 0.5): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Punch** (default 0.5): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Body** (default 0.5): changes brightness but not in one direction

## Bass (bass)

- **Wave** (default 0.5): changes brightness, noisiness but not in one direction
- **Decay** (default 0.4): longer sustain (+0.55), less peaky (-3.8 dB), louder (+3.8 dB)
- **Cutoff** (default 0.55): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Resonance** (default 0.3): noisier (+0.30); moves brightness differently in different contexts
- **Punch** (default 0.55): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Drive** (default 0.2): louder (+10.7 dB), less peaky (-3.7 dB)
- **Sub** (default 0.4): darker (-1.7 oct); changes loudness, peakiness, noisiness but not in one direction; moves low_end, highs differently in different contexts
- **Detune** (default 0.15): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)

## ByteBus FIR / R-2R (bbus)

- **Decay** (default 0.38): longer sustain (+0.86), louder (+11.0 dB), less peaky (-9.1 dB), more tonal (-0.69); moves onsets differently in different contexts
- **BusMask** (default 0.45): moves onsets differently in different contexts
- **FirTilt** (default 0.3): brighter (+1.6 oct), less low end (-0.42); changes noisiness but not in one direction; moves highs differently in different contexts
- **R2rSkew** (default 0.2): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **ClockHold** (default 0.15): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Cutoff** (default 0.6): noisier (+1.93), brighter (+1.8 oct); changes low_end but not in one direction; moves loudness, onsets differently in different contexts
- **SlewGlitch** (default 0.3): louder (+3.8 dB); moves brightness, peakiness, noisiness differently in different contexts
- **SubBit** (default 0.35): more low end (+0.20), darker (-0.6 oct), louder (+3.0 dB); moves onsets differently in different contexts

## Chord Stab (chrd)

- **Decay** (default 0.35): longer sustain (+0.75), less peaky (-10.0 dB), louder (+9.9 dB), more tonal (-1.36); moves onsets differently in different contexts
- **Spread** (default 0.5): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Cutoff** (default 0.5): noisier (+1.29)
- **Resonance** (default 0.5): noisier (+0.31)
- **Aux 4** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 5** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 6** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 7** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1

## CZ Phase Distortion (czpd)

- **Wave A** (default 0.06): changes loudness, low_end, peakiness, noisiness but not in one direction
- **Wave B / Mix** (default 0.38): changes brightness, peakiness, noisiness but not in one direction
- **DCW Depth** (default 0.72): noisier (+2.69)
- **DCW Decay** (default 0.34): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Amp Attack** (default 0.08): quieter (-8.9 dB); moves noisiness differently in different contexts
- **Amp Release** (default 0.28): longer sustain (+0.87), louder (+8.4 dB), less peaky (-7.7 dB), noisier (+0.91)
- **Ring / Noise** (default 0.0): more highs (+0.91), brighter (+5.5 oct), noisier (+5.04); changes loudness, peakiness but not in one direction; moves low_end differently in different contexts
- **Detune** (default 0.55): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)

## Digital Wave (digiwave)

- **Wave** (default 0.0): changes brightness, low_end, noisiness but not in one direction
- **Fold** (default 0.0): brighter (+0.6 oct); moves low_end, highs differently in different contexts
- **Bits** (default 0.75): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Down** (default 0.0): changes brightness but not in one direction; moves low_end, highs, onsets, noisiness differently in different contexts
- **Decay** (default 0.4): longer sustain (+0.72), louder (+6.7 dB), less peaky (-6.6 dB); moves onsets, noisiness differently in different contexts
- **Filter** (default 0.5): noisier (+1.70); moves brightness, highs, onsets differently in different contexts
- **Detune** (default 0.0): moves onsets, noisiness differently in different contexts
- **Drive** (default 0.25): louder (+8.5 dB), less peaky (-5.7 dB), longer sustain (+0.12); moves noisiness differently in different contexts

## Droid Coupled Phase (droid_coupled)

- **X** (default 0.252): changes onsets but not in one direction; moves loudness, noisiness differently in different contexts
- **Y** (default 0.354): moves brightness, low_end, highs, noisiness differently in different contexts
- **Z** (default 0.504): brighter (+0.3 oct); changes low_end, peakiness, noisiness but not in one direction; moves loudness, onsets differently in different contexts
- **W** (default 0.504): more peaky (+2.2 dB); changes noisiness but not in one direction; moves loudness, low_end, onsets differently in different contexts
- **Shaper** (default 0.0): changes loudness, brightness, peakiness, noisiness but not in one direction; moves low_end differently in different contexts
- **Filter** (default 0.0): quieter (-13.5 dB); changes peakiness, noisiness but not in one direction; moves brightness, low_end differently in different contexts
- **Attack** (default 0.1): quieter (-15.4 dB); moves onsets, noisiness differently in different contexts
- **Release** (default 0.2): longer sustain (+0.89), louder (+9.6 dB), less peaky (-9.3 dB); changes onsets, noisiness but not in one direction

## Droid Phase Feedback (droid_feedback)

- **Feedback** (default 0.252): noisier (+7.25), more highs (+0.42); changes brightness, onsets but not in one direction; moves low_end differently in different contexts
- **Modulation** (default 0.354): noisier (+1.80); changes brightness, onsets but not in one direction; moves low_end, highs differently in different contexts
- **Attack** (default 0.1): quieter (-13.9 dB); changes onsets but not in one direction
- **Release** (default 0.2): longer sustain (+0.87), more onsets (+3.4 /s), louder (+10.0 dB), less peaky (-9.7 dB)
- **Pitch Bend** (default 0.5): changes onsets but not in one direction
- **Phase Mod** (default 0.5): changes onsets but not in one direction
- **Amp Mod** (default 0.5): louder (+9.5 dB)
- **Level** (default 0.7): louder (+50.5 dB)

## Droid Two-Op FM (droid_fm)

- **Index** (default 0.252): more highs (+0.54), brighter (+3.6 oct), noisier (+2.89); moves low_end differently in different contexts
- **Ratio** (default 0.354): more highs (+0.45), noisier (+2.29), brighter (+2.0 oct), less peaky (-2.0 dB); moves low_end, onsets differently in different contexts
- **Attack** (default 0.1): quieter (-13.9 dB); moves noisiness differently in different contexts
- **Release** (default 0.2): longer sustain (+0.89), louder (+9.6 dB), less peaky (-9.5 dB), fewer onsets (-1.0 /s); changes noisiness but not in one direction
- **Pitch Bend** (default 0.5): noisier (+0.60), brighter (+0.3 oct); moves low_end, highs differently in different contexts
- **Phase Mod** (default 0.5): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Amp Mod** (default 0.5): louder (+9.5 dB)
- **Level** (default 0.7): louder (+52.9 dB)

## Droid Folded Phase (droid_fold)

- **Knee** (default 0.252): changes noisiness but not in one direction
- **Fold** (default 0.354): brighter (+2.1 oct), noisier (+1.36); changes peakiness but not in one direction; moves low_end, highs differently in different contexts
- **Attack** (default 0.1): quieter (-14.3 dB); moves onsets, noisiness differently in different contexts
- **Release** (default 0.2): longer sustain (+0.86), louder (+9.4 dB), less peaky (-9.3 dB); changes onsets, noisiness but not in one direction; moves highs differently in different contexts
- **Pitch Bend** (default 0.5): brighter (+0.3 oct); changes onsets but not in one direction; moves low_end, highs differently in different contexts
- **Phase Mod** (default 0.5): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Amp Mod** (default 0.5): louder (+9.5 dB)
- **Level** (default 0.7): louder (+50.0 dB)

## Droid Inharmonic (droid_inharm)

- **Partial 2** (default 0.252): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Partial 3** (default 0.354): changes noisiness but not in one direction
- **Attack** (default 0.1): quieter (-14.2 dB); moves noisiness differently in different contexts
- **Release** (default 0.2): longer sustain (+0.89), louder (+9.2 dB), less peaky (-9.0 dB), fewer onsets (-0.6 /s); changes noisiness but not in one direction
- **Pitch Bend** (default 0.5): brighter (+0.3 oct); changes noisiness but not in one direction
- **Phase Mod** (default 0.5): changes noisiness but not in one direction
- **Amp Mod** (default 0.5): louder (+9.5 dB)
- **Level** (default 0.7): louder (+49.8 dB)

## Droid Neural Spectrum (droid_neural)

- **X** (default 0.252): brighter (+1.5 oct), quieter (-7.0 dB), more peaky (+3.9 dB); changes noisiness but not in one direction; moves low_end, highs differently in different contexts
- **Y** (default 0.354): moves loudness, noisiness differently in different contexts
- **Z** (default 0.504): changes noisiness but not in one direction
- **W** (default 0.504): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Shaper** (default 0.0): changes loudness, brightness, peakiness, noisiness but not in one direction
- **Filter** (default 0.0): quieter (-14.4 dB), brighter (+1.3 oct), noisier (+0.95); changes peakiness but not in one direction; moves low_end, highs differently in different contexts
- **Mix** (default 1.0): noisier (+1.55), brighter (+1.1 oct), more peaky (+4.7 dB); moves loudness, low_end, highs differently in different contexts
- **Release** (default 0.2): longer sustain (+0.89), louder (+8.4 dB), less peaky (-8.3 dB); changes noisiness but not in one direction; moves onsets differently in different contexts

## Droid Recurrent Spectrum (droid_recurrent)

- **X** (default 0.252): brighter (+1.4 oct), less low end (-0.31); changes loudness, noisiness but not in one direction; moves highs, onsets differently in different contexts
- **Y** (default 0.354): moves noisiness differently in different contexts
- **Z** (default 0.504): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **W** (default 0.504): moves loudness differently in different contexts
- **Shaper** (default 0.0): changes loudness, peakiness, noisiness but not in one direction
- **Filter** (default 0.0): changes peakiness, noisiness but not in one direction; moves loudness, brightness, highs differently in different contexts
- **Mix** (default 1.0): noisier (+1.86), brighter (+0.7 oct), quieter (-4.3 dB); moves highs, peakiness differently in different contexts
- **Depth** (default 0.756): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)

## Droid Resonator Lattice (droid_resonator)

- **X** (default 0.252): louder (+17.0 dB); moves brightness, low_end, highs, peakiness, onsets, noisiness differently in different contexts
- **Y** (default 0.354): moves loudness differently in different contexts
- **Z** (default 0.504): moves loudness, brightness, low_end, highs differently in different contexts
- **W** (default 0.504): louder (+7.3 dB); moves brightness, peakiness, noisiness differently in different contexts
- **Shaper** (default 0.0): changes loudness, peakiness, noisiness but not in one direction
- **Filter** (default 0.0): less low end (-0.12); changes loudness, brightness, highs, peakiness, noisiness but not in one direction
- **Attack** (default 0.1): quieter (-19.5 dB)
- **Release** (default 0.2): longer sustain (+0.90), more onsets (+3.2 /s), louder (+10.5 dB), less peaky (-8.8 dB), more tonal (-0.34)

## Ensemble (ens)

- **Wave** (default 0.0): more onsets (+1.0 /s); changes loudness, brightness, noisiness but not in one direction; moves low_end, highs differently in different contexts
- **Spread** (default 0.45): quieter (-2.9 dB), more peaky (+2.9 dB); changes noisiness but not in one direction
- **Rate** (default 0.25): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Depth** (default 0.35): moves noisiness differently in different contexts
- **Decay** (default 0.4): longer sustain (+0.67), louder (+5.3 dB), less peaky (-5.2 dB), more tonal (-0.47)
- **Tone** (default 0.6): noisier (+0.51)
- **Bright** (default 0.3): changes noisiness but not in one direction
- **Drive** (default 0.15): louder (+9.9 dB), less peaky (-5.9 dB), longer sustain (+0.11)

## ESQ-1 Hybrid (esq1)

- **Cutoff** (default 0.5): noisier (+3.54), brighter (+2.9 oct), less low end (-0.32); changes peakiness but not in one direction; moves loudness, highs differently in different contexts
- **Reso** (default 0.2): brighter (+0.9 oct), less low end (-0.14); moves noisiness differently in different contexts
- **Wave 1** (default 0.0): changes brightness, low_end, noisiness but not in one direction
- **Osc2 Tune** (default 0.5): moves brightness, low_end differently in different contexts
- **XMod** (default 0.25): moves loudness differently in different contexts
- **Env Mod** (default 0.5): noisier (+3.81), brighter (+1.4 oct), more peaky (+2.4 dB), less low end (-0.09); moves highs differently in different contexts
- **Decay** (default 0.5): brighter (+0.5 oct), longer sustain (+0.12), louder (+2.1 dB); changes noisiness but not in one direction
- **LFO / Pan** (default 0.5): wider (+13.2 dB)

## 4-Op FM (fm4)

- **Decay** (default 0.35): **does nothing here**: the rendered file is identical at 0 and at 1
- **FmIndex** (default 0.35): **does nothing here**: the rendered file is identical at 0 and at 1
- **Cutoff** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Alg(0-3)** (default 0.28): **does nothing here**: the rendered file is identical at 0 and at 1
- **C:M Ratio** (default 0.45): **does nothing here**: the rendered file is identical at 0 and at 1
- **ModDecay** (default 0.28): **does nothing here**: the rendered file is identical at 0 and at 1
- **Op4 Fbk** (default 0.2): **does nothing here**: the rendered file is identical at 0 and at 1
- **Detune** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1

## FM Percussion (fmperc)

- **Tune** (default 0.5): more highs (+0.16), brighter (+1.1 oct); moves low_end differently in different contexts
- **Ratio** (default 0.5): moves brightness, low_end, highs, noisiness differently in different contexts
- **Index** (default 0.35): more highs (+0.19), brighter (+1.3 oct), noisier (+0.45); moves low_end differently in different contexts
- **Decay** (default 0.35): longer sustain (+0.81), louder (+13.4 dB), less peaky (-13.3 dB); changes highs but not in one direction
- **Noise** (default 0.15): brighter (+1.7 oct), more highs (+0.15), noisier (+1.08)
- **Tone** (default 0.5): brighter (+1.1 oct), noisier (+0.58), louder (+3.6 dB); changes highs but not in one direction; moves low_end, peakiness differently in different contexts
- **Punch** (default 0.4): moves noisiness differently in different contexts
- **Drive** (default 0.25): louder (+10.1 dB), less peaky (-8.3 dB); moves low_end, highs differently in different contexts

## FS77 Formant FM (fs77)

- **Decay** (default 0.45): longer sustain (+0.88), louder (+12.7 dB), less peaky (-11.7 dB); moves highs, noisiness differently in different contexts
- **FmIndex** (default 0.38): more highs (+0.40), brighter (+1.9 oct), noisier (+1.83); moves low_end differently in different contexts
- **WaveRcm** (default 0.25): changes brightness, highs but not in one direction; moves noisiness differently in different contexts
- **FormantHz** (default 0.42): changes highs but not in one direction
- **SkirtUnv** (default 0.3): moves highs, noisiness differently in different contexts
- **AlgRatio** (default 0.35): changes loudness, brightness, highs, peakiness but not in one direction; moves low_end differently in different contexts
- **FilterCut** (default 0.68): brighter (+3.4 oct), noisier (+3.28), more highs (+0.36), less low end (-0.55), louder (+11.3 dB); moves sustain differently in different contexts
- **ResoDac** (default 0.32): changes brightness, highs, noisiness but not in one direction; moves loudness, low_end, peakiness differently in different contexts

## K26 Triple VAST (k26)

- **Decay** (default 0.48): longer sustain (+0.87), louder (+11.3 dB), less peaky (-10.5 dB), more onsets (+1.8 /s); changes brightness, noisiness but not in one direction; moves highs differently in different contexts
- **SourceKey** (default 0.25): changes loudness, brightness, peakiness, noisiness but not in one direction; moves low_end, highs differently in different contexts
- **PreTilt** (default 0.52): changes loudness, brightness, low_end, peakiness, noisiness but not in one direction; moves highs differently in different contexts
- **TripleAlg** (default 0.3): changes loudness, brightness, peakiness, noisiness but not in one direction; moves highs differently in different contexts
- **FunEq** (default 0.35): changes onsets, noisiness but not in one direction; moves brightness, low_end, highs differently in different contexts
- **FunDepth** (default 0.46): more onsets (+5.3 /s), noisier (+1.22), more peaky (+2.2 dB); changes brightness but not in one direction; moves highs differently in different contexts
- **PostCut** (default 0.64): noisier (+1.96), brighter (+1.5 oct); changes low_end but not in one direction; moves loudness, highs, peakiness, onsets, sustain differently in different contexts
- **PostReso** (default 0.36): fewer highs (-0.27), quieter (-3.8 dB); changes brightness, noisiness but not in one direction; moves low_end, peakiness differently in different contexts

## Kick Drum (kick)

- **Decay** (default 0.35): longer sustain (+0.73), less peaky (-10.2 dB), louder (+9.8 dB), darker (-1.0 oct), more tonal (-0.94)
- **Drive** (default 0.35): louder (+5.7 dB)
- **Cutoff** (default 0.5): noisier (+1.59)
- **Resonance** (default 0.5): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Punch** (default 0.5): changes noisiness but not in one direction
- **Aux 5** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 6** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 7** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1

## OTIS Transwave (otis)

- **Decay** (default 0.48): longer sustain (+0.94), louder (+15.6 dB), less peaky (-14.5 dB), more tonal (-1.59), brighter (+0.7 oct); moves low_end, onsets differently in different contexts
- **TableSel** (default 0.0): louder (+9.3 dB); changes brightness, low_end, peakiness, noisiness but not in one direction; moves highs differently in different contexts
- **FramePos** (default 0.2): brighter (+1.6 oct); changes noisiness but not in one direction; moves loudness, low_end, highs, peakiness, onsets differently in different contexts
- **ScanDepth** (default 0.55): brighter (+0.8 oct); changes noisiness but not in one direction; moves loudness, peakiness, onsets differently in different contexts
- **K1Cutoff** (default 0.65): louder (+14.1 dB), brighter (+1.9 oct), less low end (-0.40), noisier (+1.04); moves highs, peakiness, onsets, sustain differently in different contexts
- **K2Reso** (default 0.3): quieter (-4.7 dB); moves highs differently in different contexts
- **FixedGrit** (default 0.25): more onsets (+1.8 /s), noisier (+0.90); moves highs differently in different contexts
- **LoopMode** (default 0.5): fewer onsets (-1.1 /s)

## OTIS Twin / Series (otis2)

- **Decay** (default 0.48): longer sustain (+0.87), louder (+10.8 dB), less peaky (-9.4 dB); moves noisiness differently in different contexts
- **TableSel** (default 0.0): changes loudness, brightness, peakiness, noisiness but not in one direction; moves low_end, highs differently in different contexts
- **FramePos** (default 0.2): changes noisiness but not in one direction
- **ScanDepth** (default 0.55): changes noisiness but not in one direction
- **FilterF1** (default 0.68): brighter (+3.1 oct), less low end (-0.73), noisier (+2.63), louder (+15.5 dB), less peaky (-12.3 dB), longer sustain (+0.42); moves highs differently in different contexts
- **FilterF2** (default 0.35): quieter (-6.6 dB); changes brightness but not in one direction
- **TwinSpread** (default 0.42): changes noisiness but not in one direction
- **ModeGrit** (default 0.45): changes noisiness but not in one direction; moves highs differently in different contexts

## Electro Percussion (perc)

- **Decay** (default 0.32): longer sustain (+0.77), louder (+12.1 dB), less peaky (-11.5 dB)
- **Mode** (default 0.1): changes loudness, brightness, highs, peakiness, sustain, noisiness but not in one direction; moves low_end differently in different contexts
- **BodyTune** (default 0.45): moves brightness, highs differently in different contexts
- **Snappy** (default 0.55): moves brightness, low_end, highs, noisiness differently in different contexts
- **MetalSpread** (default 0.5): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **BandTone** (default 0.58): more highs (+0.47), brighter (+2.7 oct); changes noisiness but not in one direction; moves loudness, low_end differently in different contexts
- **Drive** (default 0.3): louder (+11.4 dB), less peaky (-6.6 dB)
- **PitchEnv** (default 0.4): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)

## Polivoks Subtractive (pvx2)

- **Osc Wave / Mix** (default 0.34): changes brightness, noisiness but not in one direction
- **Detune / Interval** (default 0.53): brighter (+0.4 oct); moves low_end differently in different contexts
- **Cross-FM / Sync** (default 0.21): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **Cutoff** (default 0.37): noisier (+2.56), brighter (+2.0 oct), more highs (+0.23), louder (+4.8 dB), less peaky (-2.4 dB); moves low_end, sustain differently in different contexts
- **Resonance** (default 0.62): more highs (+0.08), brighter (+0.6 oct), noisier (+0.44)
- **LP/BP & Drive** (default 0.25): changes loudness, brightness, highs, peakiness, noisiness but not in one direction; moves low_end differently in different contexts
- **Env Mod** (default 0.65): noisier (+0.87), brighter (+0.7 oct); moves highs differently in different contexts
- **Decay** (default 0.36): longer sustain (+0.92), louder (+16.5 dB), less peaky (-15.5 dB), more onsets (+1.2 /s)

## SID (sid)

- **Wave** (default 0.2): changes loudness, brightness, highs, peakiness, onsets, noisiness but not in one direction; moves low_end differently in different contexts
- **Pulse** (default 0.5): moves brightness, low_end, highs, onsets, noisiness differently in different contexts
- **Cutoff** (default 0.6): noisier (+1.78), brighter (+1.7 oct); moves highs, onsets differently in different contexts
- **Resonance** (default 0.35): moves loudness, brightness, highs differently in different contexts
- **Mode** (default 0.2): changes loudness, brightness, highs, peakiness, noisiness but not in one direction
- **Decay** (default 0.4): longer sustain (+0.76), more onsets (+3.3 /s), louder (+8.5 dB), less peaky (-8.4 dB)
- **Ring** (default 0.0): **does nothing here**: the rendered file is identical at 0 and at 1
- **Drive** (default 0.15): louder (+11.1 dB), less peaky (-6.9 dB), darker (-0.3 oct); moves highs differently in different contexts

## VarSampler (smpl)

- **Decay** (default 0.35): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **ChipClk** (default 0.42): **does nothing here**: the rendered file is identical at 0 and at 1
- **Cutoff** (default 0.5): noisier (+5.16); moves loudness, onsets differently in different contexts
- **WaveBank** (default 0.5): longer sustain (+0.63); changes loudness, brightness, low_end, highs, peakiness, onsets, noisiness but not in one direction
- **LpStart** (default 0.0): **does nothing here**: the rendered file is identical at 0 and at 1
- **LpWindow** (default 0.85): **does nothing here**: the rendered file is identical at 0 and at 1
- **LpScan** (default 0.15): **does nothing here**: the rendered file is identical at 0 and at 1
- **Mode/Bit** (default 0.55): **does nothing here**: the rendered file is identical at 0 and at 1

## Sub Bass (sub)

- **Decay** (default 0.35): longer sustain (+0.75), louder (+10.0 dB), less peaky (-9.3 dB), more tonal (-0.43); moves onsets differently in different contexts
- **Drive** (default 0.5): louder (+12.0 dB)
- **Cutoff** (default 0.5): noisier (+5.94), louder (+32.4 dB), brighter (+2.7 oct), less low end (-0.30), more peaky (+2.9 dB)
- **Resonance** (default 0.5): more highs (+0.08), brighter (+0.5 oct), more peaky (+3.1 dB)
- **Aux 4** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 5** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 6** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1
- **Aux 7** (default 0.5): **does nothing here**: the rendered file is identical at 0 and at 1

## VAST FUN Synth (vast)

- **Algorithm** (default 0.12): changes loudness, brightness, highs, peakiness, noisiness but not in one direction; moves low_end differently in different contexts
- **Warp / Drive** (default 0.32): changes noisiness but not in one direction; moves brightness, low_end, highs differently in different contexts
- **FUN Equation** (default 0.1): changes the sound only slightly, or in ways these measures miss (pitch, rate, beating, stereo phase)
- **FUN Depth** (default 0.45): moves highs, noisiness differently in different contexts
- **LFO Rate** (default 0.28): moves noisiness differently in different contexts
- **Cutoff** (default 0.56): more highs (+0.58), brighter (+3.2 oct), noisier (+2.70), less low end (-0.43); changes loudness but not in one direction; moves peakiness differently in different contexts
- **Resonance** (default 0.33): more highs (+0.13), louder (+6.2 dB); changes brightness but not in one direction; moves peakiness differently in different contexts
- **Amp Decay** (default 0.48): longer sustain (+0.94), louder (+18.2 dB), less peaky (-17.1 dB), more onsets (+1.8 /s), more tonal (-0.92); moves highs differently in different contexts

## West Coast LPG (west)

- **VactrolDecay** (default 0.4): longer sustain (+0.80), louder (+6.6 dB), less peaky (-6.5 dB), more tonal (-0.57)
- **FoldDrive** (default 0.35): noisier (+2.19), brighter (+0.7 oct), quieter (-2.6 dB); moves highs differently in different contexts
- **Symmetry** (default 0.5): changes peakiness, noisiness but not in one direction
- **TzfmDepth** (default 0.25): noisier (+1.52), brighter (+0.9 oct); moves low_end, highs differently in different contexts
- **ModRatio** (default 0.5): changes brightness, noisiness but not in one direction; moves highs differently in different contexts
- **RingMix** (default 0.0): changes brightness, noisiness but not in one direction; moves low_end, highs differently in different contexts
- **LpgMode** (default 0.5): noisier (+0.96); changes loudness, peakiness, sustain but not in one direction; moves brightness, highs differently in different contexts
- **Strike** (default 0.6): noisier (+0.96)
