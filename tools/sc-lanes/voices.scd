(
var out = thisProcess.nowExecutingPath.dirname;
SynthDef(\rcMix, { |out=0, offset=0, freq=220, amp=0.06, gate=1, color=0.35, decay=0.55, air=0.2, level=1|
    var f = freq.clip(45,1200);
    var c = Lag.kr(color,0.035);
    var d = Lag.kr(decay,0.05);
    var e = EnvGen.kr(Env.asr(0.006,1,1, -4), gate, timeScale:0.18+d*1.5, doneAction:2);
    var strike = EnvGen.kr(Env.perc(0.004,1),timeScale:0.17+d*1.1);
    var body = SinOsc.ar(f,SinOsc.ar(f*2.003)*strike*(0.18+c*2.6));
    var grain = SinOsc.ar(f*3.011,0,0.18*c*strike);
    var sig = LPF.ar(body+grain, (850+c*3900).clip(150,5400))*amp*Lag.kr(level,0.025)*e*(0.24+0.76*strike);
    Out.ar(out, DelayN.ar([sig,DelayC.ar(sig,0.025,0.001+Lag.kr(air,0.05)*0.013)] * 0.68,0.1,offset*SampleDur.ir));
}).writeDefFile(out);
SynthDef(\rcTick, { |out=1, offset=0|
    var x=Impulse.ar(0)*0.15;
    Line.kr(0,1,0.04,doneAction:2);
    Out.ar(out,DelayN.ar(x,0.1,offset*SampleDur.ir));
}).writeDefFile(out);
(out +/+ "presets.scd").load;
0.exit;
)
