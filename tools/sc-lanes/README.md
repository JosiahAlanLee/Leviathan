# SuperCollider mixer audition on Linux

Use a 256-frame JACK quantum at 48 kHz. With LEV_SC_PORT set, the app opens LevReturn through pw-jack. Ordinary sessions continue to use CPAL. The Python helper owns a local scsynth with 16 output ports and connects them in pairs to sc_1 through sc_16. Only mix_1 and mix_2 feed playback. Set LEV_SC_LEFT and LEV_SC_RIGHT to your JACK playback ports for interfaces other than the Digi 003.

The tracker emits the note and its within-block sample offset through a bounded queue. SC applies that offset to the new voice. The app aligns the native score by one startup block. The block size should stay fixed during playback. LEV_SC_ALIGN_FRAMES=0 disables compensation for measurement. Timing is measured at the digital return before effects. Device latency, instrument envelopes and plugin latency are separate.

Returns enter the corresponding stereo lane before sweep, splice, the patch graph, inserts, fader, sends and capture. Replace suppresses the internal source while keeping lane processing enabled. Use Capture sample with Lane 6 or Master mix. Keep the take before using it in a project. The helper publishes an atomic Canvas state file for the offline worker.

## Local build and checks

Copy this directory to a writable lab folder. Place a build of leviathan-app beside run.py as Leviathan-Auto and a SuperCollider installation under root/usr. Set up the [Canvas XY fork](https://github.com/JosiahAlanLee/symbios-canvas/tree/feature/xy-pad) binaries canvas and symbios-canvas in ../canvas-setup/xy. Optional CLAP effects go in ../canvas-setup/effects. Supply an absolute project path with LEV_SC_PROJECT. The included audition defaults target Return Current, which is not distributed here. LEV_SC_DEF selects an rcMix-compatible definition including out and offset controls.

```sh
source sc-env.sh
printf 'includePaths:\n    - %s/share/SuperCollider/SCClassLibrary\nexcludePaths: []\n' "$sc" >lang.yaml
"$sc/bin/sclang" -D -l lang.yaml "$PWD/voices.scd"
PIPEWIRE_LATENCY=256/48000 python3 run.py
```

Use `PIPEWIRE_LATENCY=256/48000 DURATION=17 dbus-run-session -- bash isolated.sh motion` with a debug build and the 144 BPM audition to drive a sweep through Canvas and capture eight beats of lane 6 in motion.pcm. The harness also checks both CLAP curves and saves a new project beside the source with a process ID in its filename. This harness needs Xvfb, PipeWire, WirePlumber and PulseAudio utilities. The probe mode outputs reference and return pulses to the isolated server only.

## Save a performance

1. Open a project with the helper. Its SC board controls the SynthDef. A second Canvas board controls CLAP effects. The Return Current XY mapping drives Crossover cutoff and Soft Vacuum drive. Set `RETURN_CURRENT_XY=0` for the general CLAP parameter selector with depth and rate.
2. Arm **Record motion** on the SC board or **Record CLAP motion** on the rack, or both. Start transport and move the controls. CLAP takes use the original patch routing until the first point. Turning off a recorded target restores that routing. SC records colour, decay, stereo spread, return level, LFO depth and frequency. Lane choice, replacement and layering remain static.
3. Stop transport or disarm and wait for the play toggles to turn on. Each new pass replaces the take on the affected nodes. Restart from beat zero to hear it. Turn off playback to audition manually. Manual edits to CLAP modulation are temporary until recorded.
4. Save the Leviathan project after finishing the take. The project stores the SC settings and motion in `instruments.supercollider` and CLAP motion on each Patch Studio plugin. The helper uses a temporary runtime snapshot during recording. Launch the helper with the saved project to restore the SC board. If switching projects, restart the helper for the new song.

Points use transport beats and hold until the next change, including across pattern repeats. CLAP capture is limited by Canvas polling and UI telemetry. The offline stage samples its curve at each 64-frame block. SC uses 256-frame control intervals. Plugin binaries, compiled SynthDefs and referenced media remain external.

## Offline bounce on Linux

A saved take needs no Canvas process or automation sidecar. Set `CLAP_PATH` for installed effects, `LEV_SC_ROOT` to the SuperCollider prefix and `LEV_SC_DEF_DIR` to the directory containing the compiled voice. For example, from the lab folder with the environment set up above, run

```sh
CLAP_PATH="$PWD/../canvas-setup/effects" LEV_SC_ROOT="$sc" LEV_SC_DEF_DIR="$PWD" \
  ./Leviathan-Auto --render-wav "$LEV_SC_PROJECT" --stems "$PWD/bounce" --loops 2 --tail 1.5
```

Legacy projects can still use `LEV_SC_STATE` pointing to a JSON file beside the SynthDef. Embedded settings take precedence. A private scsynth -N process renders the selected stereo pairs to temporary float audio. The mixer streams these pairs into the lane sources before effects. Missing active SynthDefs and unsupported recorded CLAP targets fail the bounce.

Use the isolated compare mode for a fixed-control live capture. Set LEV_SC_CAPTURE_MASTER=1 for the master instead of the PRISM lane. Compare the internal recorder against the same eight beats of offline output. The monitor pass can include PipeWire scheduling gaps.

### Optional Linux audio thread placement

Set `LEV_SC_AUDIO_CPU` to an allowed logical CPU number to put the scsynth and Leviathan PipeWire data loops on the same CPU before routing. For example, prefix a launch with `LEV_SC_AUDIO_CPU=4`. The isolated launcher also places its own private PipeWire driver there. Desktop PipeWire and GUI thread placement stay unchanged. This requires one Linux `pw-data-loop` per process. An unavailable CPU or unexpected thread layout fails the opt-in launch. Unset the variable for normal scheduling. Compare actual captures on your machine before choosing a core.

### Preset bank and long releases

Compile voices.scd with presets.scd beside it. Run `python3 run.py --list-presets` to see the bundled names. The mixer board lists compiled voices. Set `LEV_SC_DEF=rcModal` to override a saved selection on launch. Selecting a voice affects subsequent triggers and lets existing tails finish. A tied note changes the held voice's `freq` without a new attack. A saved project stores one selection. Switching voices during a take does not record a voice-change timeline. Use the decay control to shorten overlapping releases on busy material.

Both live and offline servers request 64 MiB of real-time memory for the delay lines. The launcher surfaces rejected OSC commands even when JACK continues running. The example hardware stress runner is separate from normal lane playback. No hardware ports are changed by compiling the bank.

## Dedicated Digi 003 Rack playback on Linux

After the local build above, use the SC lane launcher with PipeWire, pw-jack and pactl. This example uses line outputs 7 and 8. Check the connected equipment and levels before starting.

```sh
python3 run.py --performance --driver-cpu 5 --outputs 7 8 --headroom 0
```

`--driver-cpu N` pins only the private PipeWire data loop. Choose an allowed logical CPU on your machine. The example uses CPU 5. The launcher checks availability before parking desktop audio. The option overrides `LEV_SC_AUDIO_CPU` for this launch so Leviathan and scsynth keep normal scheduling. Rack retains its own thread placement. Omit the flag to preserve the existing shared-CPU setting, or leave both unset for normal scheduling.

Without arguments after `--performance`, the launcher uses outputs 1 and 2 and 512 extra frames. Choose two different analog outputs (1–8). Headroom accepts 0–4096 frames. Zero removes the additional requested margin. The private graph still runs at 48 kHz with a 256-frame JACK quantum and four 256-frame ALSA periods. These settings alone cannot measure round-trip latency.

The private server keeps the Digi clock active and gives it priority over the
default dummy driver. That keeps JACK clients on the same clock while ports
are being connected. Leviathan loads the initial project and its processors
before activating its JACK callback.

This mode takes exclusive playback access to hw:D003Rack,0 and requires its FireWire multichannel desktop sink. Existing desktop streams on the rack are temporarily silent. Close other JACK clients first. The helper starts its own PipeWire server and Canvas socket and restores parked streams on normal exit, launch failure, Ctrl+C or termination. Leave the launcher running while using Leviathan. After an uncatchable kill, check the desktop sink and any lev_hold_ module with pactl before restarting. No system configuration is installed. Omit `--performance` for the shared desktop path.

Run `python3 -B -m unittest test_performance test_sc_runtime` here for device-free tests.
