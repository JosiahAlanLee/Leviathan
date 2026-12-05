# Note entry, capture preflight and wiring feedback

## Hear a note while entering it

On desktop, **Preview edits** in the tracker toolbar is on by default for the
current app session. With playback paused, a piano-key note entry sends the
edited cell to the engine and then requests one short audition using the
lane's current patch, the cell's locks and the existing mixer/routing. The
same setting applies to explicit **Enter hit** actions in the visual sampler.
The existing touch-note entry path uses the same preview command.

Only note entry requests automatic audition. Delete, Backspace, AIR,
active-state toggles, hex velocity edits, transpose, paste and undo do not.
Disabling the toggle leaves note entry and edit advance unchanged. The choice
is an editor preference for this run, not a new project-file setting.

**Audition step** explicitly hears the selected active, non-AIR step without
changing its note, undo history, edit cursor or transport position. It remains
available when Preview edits is off. Both forms require audio output and a
paused transport; the audio worker independently checks the transport at the
callback boundary so a queued preview cannot double-trigger a running note.

The preview uses the existing approximately 140 ms gate, followed by the
instrument's normal release. Held MIDI audition keeps priority on its lane.
Preview gates are not published as sequencer CV telemetry. This does not add
live note recording, change the default stereo mixer or alter score timing.

## Check capture duration before arming

**Samples → Capture sample** shows the requested duration, available duration
and the audio worker's actual sample rate and tempo. The fixed buffer remains
192,000 stereo frames:

| Audio rate | Capacity | Eight beats at 120 BPM |
| --- | --- | --- |
| 44,100 Hz | about 4.35 s | fits |
| 48,000 Hz | 4 s | fits |
| 96,000 Hz | 2 s | too long |

The panel disables **Arm capture** when the requested duration exceeds the
buffer, audio is unavailable, or valid rate/tempo telemetry has not arrived.
The request channel also rejects invalid or oversized requests before
allocating a recording buffer. It does not clamp beats or change tempo to make
a request fit.

Timing is checked again by the audio worker if it changes after arming. A
tempo change that still fits the remaining buffer keeps the original beat
end point. A slowdown that no longer fits cancels the capture with a visible
message and leaves the previous target intact. An unavailable timing value
or a sample-rate change after recording begins also cancels safely. The
existing hard frame limit remains a final bound if a clock stops advancing.
An external MIDI clock can change the worker tempo, so a near-capacity capture
can be cancelled if the remaining duration estimate grows.

Recording still starts on a transport beat and ends at the same half-open
beat boundary. The audio callback only writes into the preallocated buffer;
there is no new allocation, locking or file I/O in that path.

## Know which sample will be replaced

The target label is visible before arming:

- **Stereo take** keeps separate left and right channels and replaces the
  previous take only after a complete successful capture and **Keep capture**.
- **OtisKit slot N** replaces that slot with mono PCM calculated as
  `(L + R) / 2`, using the existing conversion. It does not change the stereo
  take, a lane's machine, its pan or its routing. The same review/Keep step
  applies to newly recorded kit samples.

In the kit editor, **Copy take as mono** states the same conversion and
replacement before the action. It leaves the source stereo take unchanged.
Cancelled, failed and oversized captures do not install partial samples.
The kit's existing total-memory validation remains in force at commit time.

## Retry a rejected cable

After an incompatible connection attempt, Patch Studio keeps the pending
endpoint selected and reports the rejection. Click another compatible port
without selecting the source again, or use **Cancel wire** / Escape.
The same behavior works when starting from an input. Selecting an already
connected pair completes the gesture without duplicating the cable.

Port hover text explains the current connection consequence: an occupied Gate
or ByteBus input replaces its prior cable; Audio and CV inputs sum additional
cables. These are existing graph semantics, exposed before connection. The
graph compiler still validates every candidate, and a rejected candidate
leaves the current graph unchanged.

## Regression coverage

App-event tests exercise note keys, the preview toggle, the audition button,
non-note edits and both egui pass budgets. Worker tests exercise audible
preview, transport suppression and unmodified sequencer CV. Capture tests
cover multiple device rates, unavailable timing, invalid durations, stale
arming estimates, tempo/rate changes, stereo frame preservation and keeping
existing take/kit destinations on failure. UI tests click the disabled and
enabled arm controls and retry an incompatible cable on the rendered canvas.

These automated checks do not substitute for physical-device latency,
subjective audition or native window/clipboard verification.

### Local native desktop check of the entry/capture PR

The release application was driven through its actual X11 window at 1600×1000,
with a live CPAL/PulseAudio output and the software Vulkan renderer. Three
paused piano-key entries produced nonzero stereo monitor output and advanced
the edit cursor while transport stayed paused. In Samples, the panel reported
the device's actual 44,100 Hz rate and 132 BPM: 16 beats requested 7.27 seconds
against a 4.35-second capacity, leaving Arm disabled. Reducing to four beats,
arming and starting playback completed a 1.82-second stereo take through the
normal application flow. This validates the native input/output path, not
physical-device latency.

The local release build and both no-std checks completed with zero warnings.
The initial application-library run passed 229 tests with two existing ignored
tests; the added exact-capacity worker regression passed separately at 48 kHz
and 96 kHz, with zero and nonzero arm positions. Both Python ByteBus suites
passed (13 tests). Cross-platform workspace checks run on the pull request.
