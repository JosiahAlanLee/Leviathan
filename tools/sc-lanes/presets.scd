/*
 * Leviathan SuperCollider Lane Preset Library (presets.scd)
 *
 * Gemini Carbon presets supplied for Leviathan. Each preset implements
 * the exact 9-control rcMix ABI expected by tools/sc-lanes/run.py and
 * crates/leviathan-app/src/sc_nrt.rs:
 *
 *   |out=0, offset=0, freq=220, amp=0.06, gate=1,
 *    color=0.35, decay=0.55, air=0.2, level=1|
 *
 * Contract & Invariants:
 *   1. Sample-accurate intra-block alignment: every voice delays its stereo
 *      output once by (offset * SampleDur.ir) via DelayN.ar to match
 *      Leviathan's 256-frame / 48 kHz quantum in both live pw-jack and NRT.
 *   2. Strict 2-channel output: every voice writes [L, R] to Out.ar(out, ...)
 *      so multichannel expansion never spills into adjacent sc_1..sc_16 pairs.
 *   3. Node lifecycle: every voice terminates via doneAction: 2 on an EnvGen
 *      gated by `gate` so voice-stealing and note-offs never leak synths.
 *   4. Byte-identical NRT bounces: noise-driven voices seed their RNG per note
 *      with RandSeed.ir so repeat `--render-wav` / `--stems` runs match bit-for-bit.
 *   5. Stock SCClassLibrary core UGens only (zero third-party sc3-plugins).
 *   6. All mixed + / * expressions are explicitly parenthesized (sclang
 *      evaluates binary math strictly left-to-right).
 *
 * Compile into tools/sc-lanes/:
 *   source sc-env.sh
 *   "$sc/bin/sclang" -l lang.yaml "$PWD/voices.scd"
 *
 * Audition or bounce any preset:
 *   LEV_SC_DEF=rcModal PIPEWIRE_LATENCY=256/48000 python3 run.py
 *
 * Preset Matrix (Canvas X = color, Canvas Y = decay, Slider = air):
 *   1. rcSubFold    - West-Coast wavefolded sub & bass (X: fold/cutoff, Y: release, Air: upper harmonic width)
 *   2. rcSuperSaw   - 7-voice detuned Splay unison into MoogFF (X: ladder cutoff/res, Y: release, Air: unison splay)
 *   3. rcGlassFM    - 3-op ratio-locked feedback FM keys/bells (X: FM index/feedback, Y: ring, Air: binaural split)
 *   4. rcPluck      - Dual Karplus-Strong physical string/harp (X: brightness/damping, Y: string ring, Air: pick width)
 *   5. rcModal      - 6-mode Euler-Bernoulli wood-to-bell resonator (X: bar->bell stretch, Y: ring, Air: mode pan)
 *   6. rcFormant    - Vowel-morphing choir & throat synth (X: A->E->I->O vowel, Y: swell/release, Air: choir detune)
 *   7. rcPWM        - Quadrature dual-pulse ensemble & sub pad (X: filter/PWM depth, Y: swell/release, Air: L/R phase)
 *   8. rcAcid       - Squelch 303 saw/pulse into MoogFF + clip (X: cutoff/squelch/drive, Y: snap/decay, Air: Haas room)
 *   9. rcCombPipe   - Overblown waveguide reed & bowed bore (X: breath edge/drive, Y: bore feedback, Air: dual-bore split)
 *  10. rcPulsar     - Synchronous Curtis Roads formant pulsar train (X: formant ratio, Y: duty/release, Air: formant split)
 *  11. rcSwarm      - 6-voice drifting Blip harmonic cluster (X: harmonics, Y: tail/diffusion, Air: drift & Splay width)
 *  12. rcDrumSynth  - Pitch-scaled nonlinear membrane & metallic perc (X: click/FM/metal, Y: drum decay, Air: metal width)
 */
(
var outDir = if(thisProcess.nowExecutingPath.notNil, {
    thisProcess.nowExecutingPath.dirname
}, {
    "."
});

// 1. West-Coast Wavefolded Sub & Bass
SynthDef(\rcSubFold, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, punch, sub, harm, drive, folded, filt, stereo;
    f = freq.clip(24, 1400);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.005, 1, 0.85, -4), gate, timeScale: 0.15 + (d * 1.35), doneAction: 2);
    punch = EnvGen.kr(Env.perc(0.002, 0.35, 1, -5), timeScale: 0.22 + (d * 0.9));

    sub = SinOsc.ar(f) * 0.55;
    harm = VarSaw.ar([f, f * (1.0 + (a * 0.0045))], 0, 0.35 + (c * 0.45));
    drive = 1.0 + (c * 3.2) + ((punch * c) * 1.8);
    folded = ((harm * drive) + ([sub, sub] * 0.35)).fold2(0.85);
    filt = RLPF.ar(
        folded,
        (f * (1.8 + (c * 6.5) + (punch * 3.0))).clip(55, 11000),
        (0.55 - (c * 0.28)).clip(0.18, 0.8)
    );
    // Keep sub fundamental mono-centered while upper folded harmonics spread with `air`
    stereo = LeakDC.ar(((filt * 0.52) + ([sub, sub] * 0.38)) * env) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

// 2. 7-Voice Detuned Splay Unison + 4-Pole MoogFF Ladder
SynthDef(\rcSuperSaw, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, fenv, detune, oscs, splayed, cutoff, stereo;
    f = freq.clip(30, 4800);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.012, 1, 1.0, -4), gate, timeScale: 0.22 + (d * 1.8), doneAction: 2);
    fenv = EnvGen.kr(Env.perc(0.008, 0.7, 1, -3), timeScale: 0.3 + (d * 1.4));

    detune = [-0.019, -0.011, -0.005, 0.0, 0.005, 0.012, 0.020] * (0.22 + (a * 0.95));
    oscs = Saw.ar((f * (1.0 + detune)).clip(25, 18000));
    splayed = Splay.ar(oscs, spread: a, level: 0.65, center: 0.0);
    cutoff = (180 + ((c * c) * 9500) + (fenv * (400 + (c * 4500)))).clip(80, 17500);

    stereo = LeakDC.ar((MoogFF.ar(splayed, cutoff, 1.1 + (c * 1.8)).tanh * 0.76) * env) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

// 3. 3-Operator Ratio-Locked Feedback FM Keys & Glass Bells
SynthDef(\rcGlassFM, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, strike, idx, modHi, modLo, carr, shaped, stereo;
    f = freq.clip(35, 4200);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.003, 1, 1.1, -4), gate, timeScale: 0.2 + (d * 2.0), doneAction: 2);
    strike = EnvGen.kr(Env.perc(0.0015, 0.85, 1, -5), timeScale: 0.18 + (d * 1.4));

    idx = (0.25 + (c * 3.4)) * (0.22 + (0.78 * strike));
    modHi = SinOsc.ar((f * 7.01).clip(40, 18500)) * ((idx * 0.45) * (f < 2600));
    modLo = SinOscFB.ar((f * [2.0, 2.0 + (a * 0.006)]).clip(40, 18000), c * 0.85) * idx;
    carr = SinOsc.ar([f, f * (1.0 + (a * 0.0015))], modLo + [modHi, modHi]);
    shaped = LPF.ar(carr, (900 + (c * 11000) + (strike * 4000)).clip(250, 18000)) * (0.28 + (0.72 * strike));

    stereo = LeakDC.ar((shaped * 0.64) * env) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

// 4. Dual Stereo Karplus-Strong Physical String / Harp
SynthDef(\rcPluck, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, burst, exc, delL, delR, ring, damp, strL, strR, stereo;
    RandID.ir(0);
    RandSeed.ir(1, 14009 + (freq * 17).round);

    f = freq.clip(32, 3200);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.002, 1, 0.85, -4), gate, timeScale: 0.2 + (d * 1.6), doneAction: 2);
    burst = (PinkNoise.ar * 0.75) + (Impulse.ar(0) * 0.45);
    exc = LPF.ar(burst, (900 + (c * 11000)).clip(400, 17500));

    delL = (1.0 / f).clip(0.0003, 0.04);
    delR = (1.0 / (f * (1.0 + (a * 0.0035)))).clip(0.0003, 0.04);
    ring = 0.35 + (d * 5.2);
    damp = (0.68 - (c * 0.62)).clip(0.04, 0.75);

    strL = Pluck.ar(exc, Impulse.ar(0), 0.045, delL, ring, damp);
    strR = Pluck.ar(DelayN.ar(exc, 0.01, a * 0.0022), Impulse.ar(0), 0.045, delR, ring * 0.97, damp);

    stereo = LeakDC.ar(([strL, strR] * 0.72) * env) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

// 5. 6-Mode Euler-Bernoulli Wood-to-Chladni-Bell Modal Resonator
SynthDef(\rcModal, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, mallet, harmR, bellR, ratios, rawFreqs, mFreqs, nyqMask, mDecays, mAmps, modes, stereo;
    RandID.ir(0);
    RandSeed.ir(1, 21013 + (freq * 19).round);

    f = freq.clip(40, 2600);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.002, 1, 1.0, -4), gate, timeScale: 0.22 + (d * 1.9), doneAction: 2);
    mallet = EnvGen.kr(Env.perc(0.0008, 0.014, 1, -6)) * (
        (WhiteNoise.ar * (0.25 + (c * 0.55))) + SinOsc.ar((f * 1.5).clip(60, 8000))
    );

    harmR = [1.0, 2.0, 3.0, 4.02, 5.01, 6.03];
    bellR = [1.0, 2.756, 5.404, 8.933, 11.34, 14.68];
    ratios = harmR + (c * (bellR - harmR));
    rawFreqs = f * ratios;
    mFreqs = rawFreqs.clip(40, 18500);
    nyqMask = rawFreqs < 18500;
    mDecays = (0.14 + (d * 2.5)) / [1.0, 1.35, 1.8, 2.4, 3.1, 4.0];
    mAmps = [1.0, 0.62, 0.42, 0.28, 0.20, 0.14] * nyqMask;

    modes = Ringz.ar(mallet * 0.075, mFreqs, mDecays) * mAmps;
    stereo = LeakDC.ar((Splay.ar(modes, spread: a, level: 0.74, center: 0.0).tanh) * env) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

// 6. Vowel-Morphing Choir & Formant Throat Synth (A -> E -> I -> O)
SynthDef(\rcFormant, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, vib, glottis, breath, src, vPos, f1, f2, f3, formants, body, stereo;
    RandID.ir(0);
    RandSeed.ir(1, 31019 + (freq * 23).round);

    f = freq.clip(45, 1600);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.035, 1, 1.0, -3), gate, timeScale: 0.25 + (d * 1.8), doneAction: 2);
    vib = SinOsc.kr(5.1, [0.0, 1.5708]) * 0.0035;
    glottis = Saw.ar(([f, f * (1.0 + (a * 0.0045))] * (1.0 + vib)).clip(35, 12000));
    breath = BPF.ar(PinkNoise.ar, 2200, 0.5) * 0.09;
    src = (glottis * 0.75) + [breath, breath];

    vPos = c * 3.0;
    f1 = SelectX.kr(vPos, [730, 530, 270, 570]);
    f2 = SelectX.kr(vPos, [1090, 1840, 2290, 840]);
    f3 = SelectX.kr(vPos, [2440, 2480, 3010, 2410]);

    formants = (BPF.ar(src, f1.clip(150, 4000), 0.12) * 1.8)
        + (BPF.ar(src, (f2 * [1.0, 1.0 + (a * 0.03)]).clip(300, 8000), 0.10) * 1.35)
        + (BPF.ar(src, f3.clip(800, 12000), 0.14) * 0.75);
    body = Formant.ar([f, f * (1.0 - (a * 0.003))], f1.clip(150, 4000), 260) * 0.22;

    stereo = LeakDC.ar(((formants + body) * 0.78) * env) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

// 7. Quadrature Dual-Pulse PWM Ensemble & Sub Pad
SynthDef(\rcPWM, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, lfo, pw, p1, p2, sub, mix, stereo;
    f = freq.clip(30, 3600);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.025 + (d * 0.12), 1, 1.1, -3), gate, timeScale: 0.25 + (d * 1.9), doneAction: 2);
    lfo = SinOsc.kr(0.85 + (c * 2.4), [0.0, 1.5708 * a]);
    pw = (0.5 + (lfo * (0.15 + (c * 0.32)))).clip(0.08, 0.92);

    p1 = Pulse.ar([f, f * (1.0 + (a * 0.005))], pw);
    p2 = Pulse.ar([f * (1.0 - (a * 0.004)), f * 1.001], 1.0 - pw) * 0.7;
    sub = SinOsc.ar(f * 0.5) * 0.42;
    mix = (p1 + p2 + [sub, sub]) * 0.34;

    stereo = LeakDC.ar(
        RLPF.ar(mix, (220 + ((c * c) * 11500)).clip(90, 17500), (0.65 - (c * 0.32)).clip(0.2, 0.85)) * env
    ) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

// 8. Resonant 303 Squelch Acid Bass & Lead
SynthDef(\rcAcid, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, fenv, osc, cut, res, mono, stereo;
    f = freq.clip(28, 2400);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.003, 1, 0.45, -4), gate, timeScale: 0.12 + (d * 1.1), doneAction: 2);
    fenv = EnvGen.kr(Env.perc(0.003, 0.32, 1, -5), timeScale: 0.18 + (d * 1.25));

    osc = (Saw.ar(f) * (1.0 - (c * 0.45))) + (Pulse.ar(f, 0.5) * (c * 0.55));
    cut = ((f * (1.2 + (c * 7.5))) + (fenv * (350 + (c * 6800)))).clip(55, 17000);
    res = (1.3 + (c * 2.35)).clip(0.5, 3.75);
    mono = (MoogFF.ar(osc, cut, res) * (1.2 + (c * 1.6))).softclip * 0.68;

    stereo = LeakDC.ar([mono, DelayC.ar(mono, 0.025, 0.0002 + (a * 0.011))] * env) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

// 9. Overblown Waveguide Reed & Bowed Pipe
SynthDef(\rcCombPipe, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, jet, core, boreDt, bore, stereo;
    RandID.ir(0);
    RandSeed.ir(1, 41023 + (freq * 29).round);

    f = freq.clip(40, 2400);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.02, 1, 0.9, -4), gate, timeScale: 0.2 + (d * 1.7), doneAction: 2);
    jet = BPF.ar(PinkNoise.ar, (f * (1.5 + (c * 4.0))).clip(120, 14000), 0.35) * (0.35 + (c * 0.55));
    core = (VarSaw.ar([f, f * (1.0 + (a * 0.003))], 0, 0.25 + (c * 0.5)) * 0.35)
        + [jet, DelayN.ar(jet, 0.01, a * 0.003)];

    boreDt = (1.0 / [f, f * (1.0 - (a * 0.0025))]).clip(0.0004, 0.03);
    bore = CombC.ar(core, 0.035, boreDt, 0.15 + (d * 1.6));

    stereo = LeakDC.ar(
        (LPF.ar((bore * (0.45 + (c * 0.8))).tanh, (700 + (c * 9500)).clip(250, 16500)) * 0.62) * env
    ) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

// 10. Synchronous Curtis Roads Formant Pulsar Train
SynthDef(\rcPulsar, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, ratio, formL, formR, bw, pulL, pulR, sub, stereo;
    f = freq.clip(28, 2200);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.006, 1, 0.9, -4), gate, timeScale: 0.18 + (d * 1.6), doneAction: 2);
    ratio = 1.5 + (c * 10.5);
    formL = (f * ratio).clip(80, 17500);
    formR = (f * (ratio * (1.0 + (a * 0.08)))).clip(80, 17500);
    bw = (f * (0.75 + ((1.0 - (d * 0.65)) * 3.2))).clip(60, 12000);

    pulL = Formant.ar(f, formL, bw);
    pulR = Formant.ar(f * (1.0 + (a * 0.002)), formR, bw);
    sub = SinOsc.ar(f) * 0.24;

    stereo = LeakDC.ar(((([pulL, pulR] * 0.58) + [sub, sub]) * 0.72) * env) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

// 11. 6-Voice Drifting Blip Harmonic Swarm & Allpass Diffuser
SynthDef(\rcSwarm, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, drift, vFreqs, nharm, weights, voices, splayed, diffused, stereo;
    RandID.ir(0);
    RandSeed.ir(1, 51029 + (freq * 31).round);

    f = freq.clip(32, 2400);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.04, 1, 1.25, -3), gate, timeScale: 0.28 + (d * 2.1), doneAction: 2);
    drift = LFNoise1.kr([0.45, 0.53, 0.61, 0.68, 0.77, 0.86]) * (0.002 + (a * 0.016));
    vFreqs = ((f * [0.5, 1.0, 1.002, 1.498, 2.0, 2.997]) * (1.0 + drift)).clip(28, 14000);
    nharm = (2.0 + (c * 26.0)).clip(1.0, (16000.0 / vFreqs).clip(1.0, 40.0));
    weights = [0.45, 1.0, 0.9, 0.45 * c, 0.55, 0.35 * c];

    voices = Blip.ar(vFreqs, nharm) * weights;
    splayed = Splay.ar(voices, spread: a, level: 0.62, center: 0.0);
    diffused = AllpassC.ar(splayed, 0.04, [0.011, 0.017] * (0.3 + (a * 0.7)), 0.08 + (d * 0.55));

    stereo = LeakDC.ar((diffused * 0.78) * env) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

// 12. Pitch-Scaled Nonlinear Electro Membrane & Metallic Percussion
SynthDef(\rcDrumSynth, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f, c, d, a, lvl, dt, env, ampEnv, pEnv, bodyF, membrane, metalSrc, metal, hiBlend, snap, mono, stereo;
    RandID.ir(0);
    RandSeed.ir(1, 61031 + (freq * 37).round);

    f = freq.clip(28, 5000);
    c = Lag.kr(color.clip(0, 1), 0.035);
    d = Lag.kr(decay.clip(0, 1), 0.05);
    a = Lag.kr(air.clip(0, 1), 0.05);
    lvl = Lag.kr(level.clip(0, 4), 0.025);
    dt = (offset * SampleDur.ir).clip(0, 0.095);

    env = EnvGen.kr(Env.asr(0.001, 1, 0.7, -4), gate, timeScale: 0.12 + (d * 1.2), doneAction: 2);
    ampEnv = EnvGen.kr(Env.perc(0.001, 0.55, 1, -5), timeScale: 0.18 + (d * 1.45));
    pEnv = EnvGen.kr(Env.perc(0.0005, 0.045, 1, -6));

    bodyF = (f * (1.0 + (pEnv * (1.8 + (c * 3.5))))).clip(28, 14000);
    membrane = (SinOsc.ar(bodyF, SinOsc.ar((bodyF * 1.514).clip(40, 18000)) * ((c * 2.2) * pEnv)) * 1.35).tanh;

    metalSrc = (Pulse.ar((f * [1.0, 1.47, 1.83, 2.39]).clip(80, 17500), 0.48).sum * 0.35) + (WhiteNoise.ar * 0.7);
    metal = BPF.ar(metalSrc, (900 + (f * 2.5) + (c * 7500)).clip(300, 17500), 0.45);
    hiBlend = (((f - 110.0) / 550.0).clip(0.0, 0.85)) * (0.35 + (c * 0.65));
    snap = EnvGen.kr(Env.perc(0.0004, 0.022, 1, -6)) * metal;

    mono = (((membrane * (1.0 - (hiBlend * 0.65))) + (metal * hiBlend) + (snap * (0.25 + (c * 0.75)))) * ampEnv) * 0.68;
    stereo = LeakDC.ar([mono, DelayC.ar(mono, 0.02, (a * 0.0065) * (0.2 + hiBlend))] * env) * (amp * lvl);
    Out.ar(out, DelayN.ar(stereo, 0.1, dt));
}).writeDefFile(outDir);

)
