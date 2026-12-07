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

Lane numbers run from 0 to 7. Each listed lane takes its audio from clips and
can list up to 128 of them. Paths are relative to the project file. To move the
project and WAVs together, preserve their relative layout. Desktop Save As
rebases the paths if the project moves to another folder.

A clip without `loop_bars` plays once. A loop repeats after that many four-beat
bars, at the session tempo when it starts. The loop plays the source at its
original speed, trims any extra audio, and leaves a gap if the file is shorter
than the specified length. A short ramp smooths the seam. Set `bpm` to the
source tempo if known. A mismatch appears in the tracker and in CLI diagnostics.
Existing clips keep the timing they had at launch after a tempo change.

## Triggering and mixing

The `midi` number in an active tracker note is the index into the lane's
`clips` array. The first clip is 0. Each note onset can trigger a clip, including
a tied note or a ratchet. Probability, fill, nudge, swing and chain mutes still
apply. The clip index ignores pitch transposition. AIR rows skip the trigger.
In the tracker, the lane header shows the playing clip index, and hovering it
shows the filenames of overlapping clips.

Use bits 0–3 of the note's `lock.mask` to set these slots in `lock.values`.

| Slot | Value | Default |
| --- | --- | --- |
| 0 | Start offset in beats from the start of the file. Multiply bars by four. | 0 |
| 1 | Linear gain from 0 to 4. | 1 |
| 2 | Fade-in in milliseconds, from 0 to 60,000. | 0 |
| 3 | Fade-out in milliseconds, from 0 to 60,000. | 5 |

A one-shot plays to the end, regardless of the tracker gate length. A one-shot
offset past the end is silent. Loop offsets wrap within their loop length.
A lane can play four clips at once. A clip that starts over existing audio
ramps in over at least 5 ms. Retriggering the same clip fades out the previous
instance over 5 ms. A fifth clip replaces the oldest one with the same short
crossfade. To stop an individual clip,
trigger its index with gain 0 and specify the desired fade-out. The lane fader
and mixer locks apply to the sum of the clips. When transport stops, any
remaining clips fade out. During a WAV export tail, one-shots can finish and
loops fade out.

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
two four-bar loops on lane 1, then enters a 128-second stereo segment eight bars
into its source on lane 2. The pattern chain lets the segment play out.

The segment-offset test synthesizes the WAVs. To make a local copy beside the
example JSON, run this from the repository root. This creates a new
`docs/clip-lanes-audio/` folder.

```sh
LEVIATHAN_CLIP_FIXTURE_DIR="$PWD/docs" cargo test -p leviathan-app clip_segment_enters_at_the_exact_bar_offset_in_stems
leviathan-app --render-wav docs/clip-lanes-example.leviathan.json --stems clip-example-stems --chain
```
