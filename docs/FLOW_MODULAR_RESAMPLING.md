# Modular resampling and capture review

The Samples deck (F5) can capture **Master mix** and **Modular aux**, in addition
to the existing lane and BEND taps. Recording still begins on a transport beat
and uses the bounded 192,000-frame recorder. The tap selector does not alter
routing, mixer levels, pan, effects, or the live output.

| Source | Recorded signal |
| --- | --- |
| Lane 1–8 | Lane after its gain and pan, before the master bus |
| BEND return | Stereo BEND return before the master limiter |
| Master mix | Complete stereo master after effects and limiter, excluding monitor audition |
| Modular aux | Stereo patch aux at the graph's current aux gain, before master effects and limiter |

The modular aux can exceed full scale before the master limiter. Like existing
capture taps, recording converts to signed 16-bit PCM and clips out-of-range
samples; it does not normalize the patch or change its gain.

## Record, review, keep

1. Choose a source and duration in Samples, then arm and play.
2. When recording finishes, **Review capture** shows its source, duration,
   sample rate, and destination. The installed take or kit sample stays intact.
3. **Audition capture** plays the candidate through the existing monitor player.
   **Stop audition** stops that preview. Its existing short monitor ramp and
   monitor gain do not change the stored recording.
4. **Keep capture** replaces the destination and publishes it to audio.
   **Discard capture** leaves the installed sample intact. Resolve the candidate
   before arming another recording.

A stereo take preserves both channels. A kit destination explicitly uses mono
`(L + R) / 2`; audition and Keep share that same converted sample. Copying a kept
stereo take into an OtisKit slot uses the same conversion as before.

The destination is remembered when recording is armed. If the sample at that
destination changes before Keep, the newer sample is retained and the review
explains why the candidate cannot overwrite it. Opening a project clears the
review. An unkept recording is temporary and is not included in project saves.

To play a kept stereo take, choose a compatible lane and set its input to
**Capture sample** in Routing (F4). SMPL preserves stereo; OTIS, OT2, and VAST
retain their documented mono processing. Keeping a recording does not change
the lane's machine or routing.

## Regression coverage

- Master capture equals the rendered master; modular aux capture equals the
  asymmetric stereo aux signal. Capturing either leaves the live mix identical
  to rendering without a tap. An absent patch records silent aux.
- Review and discard do not replace the existing sample. Keep installs exactly
  the candidate used for audition, including explicit kit mono conversion.
- Project and destination generation checks reject stale commits.
- The application publishes `InstallTake` only on Keep and stops monitor
  audition after Keep or Discard. Existing retained snapshots own PCM through
  callback transitions.

No project-format changes, keyboard shortcuts, or new `AudioCommand` variants.

## Native and automated verification

The integrated release app suite passed **237 tests**, with two existing ignored
tests and zero warnings. Both no-std checks and the stereo master/aux DSP
regression passed. A final release build also passed after shortening the status
label and enlarging the source menu to show all choices at normal desktop size.

The native X11 app was driven with a live CPAL/PulseAudio output and Mesa Vulkan
renderer. In the existing Glass Registers session, both Master mix and Modular
aux completed four-beat captures at the reported 44,100 Hz and 104 BPM. The
review's Audition and Stop controls were exercised. Saving before Keep wrote no
take; Discard returned to capture without installing that candidate. A subsequent
Modular aux recording was kept and saved through the GUI.

The saved take contained **101,770 stereo frames** (about 2.30771 seconds).
101,750 frames had different left and right samples; the two channel peaks were
8,278 and 8,656 in signed 16-bit PCM. The saved project's channel settings,
patterns and lane patches matched the source project. This checks preservation
of stereo and musical configuration through capture, review, Keep and save.
It does not measure physical audio-device latency.
