# SuperCollider mixer audition on Linux

Use a 256-frame JACK quantum at 48 kHz. With LEV_SC_PORT set, the app opens LevReturn through pw-jack. Ordinary sessions continue to use CPAL. The Python helper owns a local scsynth with 16 output ports and connects them in pairs to sc_1 through sc_16. Only mix_1 and mix_2 feed playback. Set LEV_SC_LEFT and LEV_SC_RIGHT to your JACK playback ports for interfaces other than the Digi 003.

The tracker emits the note and its within-block sample offset through a bounded queue. SC applies that offset to the new voice. The app aligns the native score by one startup block. The block size should stay fixed during playback. LEV_SC_ALIGN_FRAMES=0 disables compensation for measurement. Timing is measured at the digital return before effects. Device latency, instrument envelopes and plugin latency are separate.

Returns enter the corresponding stereo lane before sweep, splice, the patch graph, inserts, fader, sends and capture. Replace suppresses the internal source while keeping lane processing enabled. Use Capture sample with Lane 6 or Master mix. Keep the take before using it in a project. The helper publishes an atomic Canvas state file for the offline worker.

## Local build and checks

Copy this directory to a writable lab folder. Place a build of leviathan-app beside run.py as Leviathan-Auto and a SuperCollider installation under root/usr. Set up the [Canvas XY fork](https://github.com/JosiahAlanLee/symbios-canvas/tree/feature/xy-pad) binaries canvas and symbios-canvas in ../canvas-setup/xy. Optional CLAP effects go in ../canvas-setup/effects. Supply an absolute project path with LEV_SC_PROJECT. The included audition defaults target Return Current, which is not distributed here. LEV_SC_DEF selects an rcMix-compatible definition including out and offset controls.

```sh
source sc-env.sh
printf 'includePaths:\n    - %s/share/SuperCollider/SCClassLibrary\nexcludePaths: []\n' "$sc" >lang.yaml
"$sc/bin/sclang" -l lang.yaml "$PWD/voices.scd"
PIPEWIRE_LATENCY=256/48000 python3 run.py
```

Use `PIPEWIRE_LATENCY=256/48000 DURATION=17 dbus-run-session -- bash isolated.sh motion` with a debug build and the 144 BPM audition to drive a sweep through Canvas and capture eight beats of lane 6 in motion.pcm. This harness needs Xvfb, PipeWire, WirePlumber and PulseAudio utilities. The probe mode outputs reference and return pulses to the isolated server only.

## Record a gesture

Arm **Record motion** and play from the start. Move the XY pad, spread, return level, LFO depth or frequency. Stop transport or disarm to replace the previous take and enable **Play motion**. Restart from beat zero to hear it. Disable playback for manual control. An idle arm leaves the previous take intact.

Canvas is polled about every 24 ms. Each change holds until the next change on the transport beat timeline. The first and last settings extend outside the take. For a longer performance, record across multiple pattern repeats. Finish the take before bouncing. Back up offline-mixer.json alongside the project or give each song its own LEV_SC_STATE path in the SynthDef directory. The helper stores one take per file. Lane selection, layer and replacement are static.

Separately, LEVIATHAN_CANVAS=1 enables live CLAP parameter audition via CANVAS_SOCKET. RETURN_CURRENT_XY=1 enables the Crossover and Soft Vacuum mapping on compatible patches. These plugin auditions are live only.

## Offline bounce on Linux

The GUI helper sets LEV_SC_ROOT to the installation prefix containing bin/scsynth and lib/SuperCollider/plugins. LEV_SC_STATE names a JSON snapshot next to the compiled SynthDef. For the CLI, supply both variables to the regular --render-wav command. example.json selects rcMix in replacement mode on Lane 6. Without a snapshot variable the native renderer is unchanged. With an inactive snapshot it skips SC. Missing active definitions and failed synth renders stop the export.

The worker reads the controls and enabled motion once and uses the same gate transitions as the live bridge. A score prepass emits relative OSC bundles. A private scsynth -N process renders only the selected stereo pairs to temporary float audio. The normal pass streams these pairs into the lane source before effects. The 256-frame scheduling interval matches the audition configuration. The offline LFO begins at phase zero. Controls are stored separately from project JSON.

Use the isolated compare mode for a fixed-control live capture. Set LEV_SC_CAPTURE_MASTER=1 for the master instead of the PRISM lane. Compare the internal recorder against the same eight beats of offline output. The monitor pass can include PipeWire scheduling gaps.
