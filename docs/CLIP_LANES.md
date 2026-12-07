# Clip lanes

Clip lanes play stereo or mono WAV files from disk references in a project.
Leviathan decodes the audio when it opens the project. It keeps the original
pitch and speed at every supported export rate. Each clip lane goes through
the usual inserts, EQ, Drive, fader, pan and sends. Its audio appears in the
lane meters, probes, and native stem exports as `<lane>-clip.wav`, with the
zero-based lane number in the filename.

## Project fields

Put the clip settings under `instruments`.

```json
{
  "clip_lanes": {
    "lanes": [
      {
        "lane": 0,
        "clips": [
          {"path": "audio/loop.wav", "loop_bars": 4, "bpm": 150},
          {"path": "audio/long-take.wav", "bpm": 150}
        ]
      }
    ]
  }
}
```

Lane numbers run from 0 to 7. Each listed lane uses clips as its source and
can list up to 128 of them. Use paths relative to the project file. To move
the project and WAVs together, preserve their relative layout. Desktop Save As
rebases the paths if the project moves to another folder.

Use mono or stereo RIFF/WAVE files at 1–768 kHz. Clips accept PCM at 8, 16, 24,
or 32 bits and float audio at 32 or 64 bits. Float files retain peaks above
0 dBFS, so use clip gain or the fader to trim them before mixing.

A clip without `loop_bars` plays once. A loop repeats after that many four-beat
bars on the song clock, even across pattern and tempo changes. Playback keeps
the file's original pitch and speed. Each pass trims excess audio or leaves a
gap if the file is short. A short ramp smooths the seam. At fixed tempo, loop
passes read identical samples. When a bar falls between samples, a pass can
hold its final sample for one extra frame to stay on the song clock. Set
`bpm` to the source tempo if known. A mismatch appears in the tracker and in
CLI diagnostics.

## Triggering and mixing

The `midi` number in an active tracker note is the index into the lane's
`clips` array. The first clip is 0. Each note onset can trigger a clip, including
a tied note or a ratchet. Probability, fill, nudge, and swing still apply.
The clip index ignores pitch transposition and uses the note gain lock
for amplitude. A note that references a missing clip fails project validation.
In the tracker, the lane header shows the playing clip index, and hovering it
shows the filenames of overlapping clips.

Use bits 0–3 of the note's `lock.mask` to set these slots in `lock.values`.

| Slot | Value | Default |
| --- | --- | --- |
| 0 | Start offset in beats from the start of the file. Multiply bars by four. | 0 |
| 1 | Linear gain from 0 to 4. | 1 |
| 2 | Fade-in in milliseconds, from 0 to 60,000. | 5 |
| 3 | Fade-out in milliseconds, from 0 to 60,000. | 5 |

A clip keeps playing across blank rows, pattern repeats, and chain steps.
Revisiting the same pattern row leaves its still-playing clip alone. A new
note for the same clip on a different row or pattern retriggers it with a
5 ms crossfade. Ratchets can retrigger within the original row visit.
A different clip can overlap it. A fifth clip replaces the oldest one with a
short crossfade. A one-shot ends at the end of its file. An offset past the
end stops any previous instance. Loop offsets wrap within the loop length.

An active AIR row sends a note-off to every clip on the lane. A chain entry's
`mute_mask` also fades out every clip on that lane over 5 ms and blocks new
triggers for that entry. Playback resumes with a fresh trigger in an unmuted
entry. To stop an individual clip, trigger its index with gain 0 and set the
desired fade-out. Mixer locks and the lane fader apply to the sum of the clips.

During a WAV export tail, loops fade out and one-shots can play until the file
ends. The render keeps the requested length. With clip lanes, the master,
stems, and mix probes fade to silence over the last 5 ms, or over the longer
duration set by the export end-fade option.

The total decoded audio budget defaults to 4 GiB across all clip lanes. Set
`instruments.clip_lanes.memory_budget_bytes` to change it. The budget counts
8 bytes per source frame, including mono frames duplicated to stereo. Repeated
references to the same file share its frames. Thirty minutes of stereo audio
at 48 kHz uses 691,200,000 bytes of decoded PCM, about 659 MiB. Resampler
tables and other project data use additional memory. If the budget is exceeded,
the project fails to open before playback or export begins.

Use native WAV or stem export for clip lanes. Heavy export rejects them.

## Generated example

[Open the example project](clip-lanes-example.leviathan.json). It introduces
two four-bar loops on lane 0, then enters a 128-second stereo segment eight bars
into its source on lane 1. The segment uses the default 5 ms fade-in. The
pattern chain lets it play out.

The segment-offset test synthesizes the WAVs. To make a local copy beside the
example JSON, run this from the repository root. This creates a new
`docs/clip-lanes-audio/` folder.

```sh
LEVIATHAN_CLIP_FIXTURE_DIR="$PWD/docs" cargo test -p leviathan-app clip_segment_enters_at_the_exact_bar_offset_in_stems
leviathan-app --render-wav docs/clip-lanes-example.leviathan.json --stems clip-example-stems --chain
```
