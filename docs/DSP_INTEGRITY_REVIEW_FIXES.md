# DSP integrity corrections from the native application review

Based on `a9535d8`, branch `fix/dsp-signal-loop-integrity`.

The review reproduced a non-transparent dry insert setting, cancelled stereo wet
audio, missing inserts on modular lane returns, looper restarts during small tempo
corrections, misaligned overdubs after retriggering, and stereo cancellation in
audio-to-shader analysis. This change corrects those behaviors in the shared DSP
path used by live playback and native WAV rendering.

## Audible changes

These changes can alter existing projects that use lane inserts or Pickup Looper.

- **Mix 0% is dry.** Finite input within the existing ±4 headroom passes unchanged,
  matching Off. Enabled effects keep their wet history warm at zero mix. Wet audio
  is saturated before blending, so moving Mix toward zero approaches the original
  signal continuously. Existing partially wet presets lose the unintended
  saturation previously applied to the dry contribution.
- **Wet inserts preserve stereo.** Chorus and Phaser have separate left/right
  histories with shared modulation. Ring multiplies each channel by the same
  carrier. There is no averaging or crossfeed between channels. Existing stereo
  projects can sound wider, and opposite-polarity content no longer disappears
  at full wet. The mixer labels this processor **Stereo insert** and explains its
  location and dry endpoint.
- **Modular lane returns pass through the destination insert.** Selecting a lane
  insert now processes the audio actually returned to that lane. No state is
  advanced twice and no sample-value comparison decides whether an insert runs.
- **Looper tempo tracking preserves phase.** A small BPM correction resizes the
  loop window while retaining normalized read/write positions to the nearest
  sample. Explicit Beats edits still re-anchor. Retriggering while Record remains
  high keeps overdubbing aligned with the restarted playback head.

Off retains its existing finite-input headroom. Full-wet processed audio is
bounded to ±1; intermediate mixes retain the dry contribution's headroom.
Non-finite input samples become zero per channel. Invalid parameter values fall
back to the corresponding declared default, and finite parameters clamp to 0–1.

## Routing contract

The lane path is now:

1. Render the instrument, capture, or legacy routed source, including existing
   sweep/splice processing and release tails.
2. Expose pre-insert, pre-fader stereo taps to the modular graph.
3. Select the original or graph-returned lane source.
4. Apply that lane's stereo insert once.
5. Apply the already-slewed fader and pan, derive sends, and publish capture/stems.

This moves the modular `LaneAudio` tap before the new lane insert. Legacy immediate
lane-to-lane inputs also receive their source before its insert while retaining
the existing source fader/pan. Such inputs still cannot see a later graph return
retroactively. A project that relied on its source insert coloring those taps
should put the intended processor on the destination lane. Explicit modular AUX
returns retain their direct route to the master.

## Looper boundaries

The looper continues to use caller-owned stereo storage, up to eight seconds for
each of two slots. Unrelated graph edits retain captured samples and head state.
Free/Composition transport behavior and the overdub feedback formula are unchanged.
Trig edges, directly patched tracker retriggers, and control Trigger actions all
realign held recording with playback.

This change does not time-stretch captured audio. Changing tempo changes the active
window and maps its heads; sample-position rounding can skip or repeat an adjacent
sample. Large tempo changes can expose previously unrecorded storage or shorten
the audible window. A requested beat window exceeding eight seconds remains
clamped to the storage limit. Explicit Beats edits and Reset remain deliberate
discontinuities.

## Stereo-power analysis

The analyzer now filters left and right independently, averages their powers,
and takes the square root. This makes matching and opposite-polarity stereo tones
produce equal level/band readings. One active channel contributes half the stereo
power. Invalid samples cannot discard the other channel's valid signal or poison
its filter state. Audio output samples are untouched by analysis.

Existing audio-reactive visuals can react more strongly to wide or anti-phase
material because the former cancellation is removed. The compact analyzer remains
below its 128-byte bound. Independent insert histories add about 3.2 KiB across
six lanes; the rack retains an explicit 270 KiB upper bound. No allocation, lock,
file access, or network operation is added to sample processing.

## Compatibility with open test work

[PR #171](https://github.com/JosiahAlanLee/Leviathan/pull/171), branch
`inkling/tests-dsp-audio-analysis` at `897318a`, includes
`stereo_frames_are_averaged_before_analysis`. Its assertion that `[0.5, -0.5]`
produces silence encodes the old cancellation. Replace that assertion with
stereo-power equivalence before integrating those tests. This branch does not
merge or modify that PR. Its other finite-input, reset, and snapshot tests remain
compatible with the new contract.

## Verification

Focused regressions cover:

- Transparent zero Mix after warmup, continuous approach to dry, bounded full wet,
  finite-input recovery, declared defaults, and independent stereo wet histories.
- Final source/return insert ordering, exactly one state advance per frame,
  identical lane capture/stem processing, and pre-insert modular source taps.
- Repeated small BPM corrections without restarting or walking loop phase,
  explicit musical-length re-anchoring, storage bounds, and all three held-record
  retrigger routes.
- Equal in-phase/anti-phase analysis, channel-swap symmetry, single-channel power,
  and recovery from invalid samples on either channel.

The four previously ignored lane-insert tests are active. Their inconsistent
default and bypass-range assertions were corrected to the declared contract;
the dry-mix test now verifies a repaired implementation.

Focused local results (Rust 1.100.0, Linux, test/dev debug information disabled):

| Check | Result |
| --- | --- |
| Lane-insert tests, including all four previously ignored checks | 23 passed, 0 ignored |
| Analyzer, loop-buffer, final-source routing, source-tap and capture/stem checks | 16 passed |
| Pickup-related runtime, control and existing pickup tests | 7 passed |
| `cargo check -p leviathan-dsp --no-default-features` | passed, no warnings |
| `git diff --check` | passed |

Full core/DSP no-std, workspace all-target build, and workspace test checks remain
the integrated PR branch's required gates.
