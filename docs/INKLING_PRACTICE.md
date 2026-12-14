# Practice: a local language model learns an instrument by playing it

13 December 2026

*This continues [Teaching a local language model to write music, and then to hear it](INKLING_WRITES_AND_HEARS.md).
That record covers how the model writes Leviathan projects and how its ears were trained. This one covers what came
next: practice sessions, what went wrong in them, and what that suggests for software work with the same model.*

## Summary

Inkling 2 Mini, a model small enough to run on one Mac, now practises Leviathan the way a player would. In short
studies of one sound machine at a time, it writes a small pattern, hears the render within seconds and keeps a page of
lessons. Its weights were not changed. Everything here is harness: the room it plays in, what the room shows it, and
when.

- **Scale so far:** 28 sessions over two days, 30 studies, 2,102 takes asked for, 1,961 rendered and heard (93%), and 115
  lessons written or rewritten.
- **The model is a willing, fast player and an unreliable witness.** It plays steadily and follows a method once one is
  given. When it summarises what it found, though, it often keeps an old claim its own takes contradict, or credits a
  change to the wrong knob.
- **What fixed that was the harness, not the prompt wording.** The room now shows the model its own measured takes, and
  what changed between them, at the moment it writes a lesson. It names what is left to try, and when the model says it
  is done it moves to the next study. In the latest session, every take used the machine being studied, and the figures
  in the new lessons matched the takes.
- **Practice found bugs in the instrument.** A sweep that grew out of the practice found 57 of 256 knobs with no
  measurable effect. Two engines that ignored most of their knobs were fixed.
- **The same pattern already writes tests.** A queue built the same way has run 121 test-writing jobs on this
  repository. Those produced 81 draft pull requests, and the owner merged 77 of them.
- **It can be checked.** The scripts, the full practice log and the queue's record are in
  [`tools/inkling-practice/`](../tools/inkling-practice/README.md). Leviathan renders the same etude to the same audio,
  so any logged take can be re-rendered and measured again.

## The setup

| Piece | What it is |
|---|---|
| Model | Inkling 2 Mini, 4-bit, served by oMLX on a Mac Studio (M4 Max, 36 GB). |
| Working memory | [Zap](https://github.com/tkellogg/zap), a research runtime that gives the model a `zap` tool. With it the model releases blocks of its own context and leaves itself a note of up to 1,200 characters. The room runs the model through Zap's runtime. |
| Instrument | Leviathan's command-line build, from a separate clone pinned to a known commit. Each take is rendered with no window. |
| Ears | The adapter from the earlier record (32 audio tokens from MERT features), retrained on the room's own takes (version 4, below). |
| Driver | A Python script that runs the conversation, renders and measures each take, and keeps the log. |

One model holds the GPU at a time. A lock script pauses the job queue, waits for any running job and unloads other
model instances before a session starts. It also refuses to start while a 3D render is running.

### What the model can do

It has five tools besides `zap`:

| Tool | What it does |
|---|---|
| `play(etude)` | Builds a full project from a short JSON *etude*, validates it, renders it and returns a hearing report. |
| `manual(topic)` | The etude format, the machines and their parameters, and sections of this repository's docs. |
| `learn(topic, text)` | Writes the lesson for one topic, up to 800 characters, replacing any earlier one. |
| `recall(topic)` | Reads the lessons page or one lesson. |
| `note(text)` | A scratch notebook. |

An etude is much smaller than a project:

```json
{"bpm": 120, "rows": 16, "loops": 1, "swing": 0.5,
 "lanes": [{"machine": "smpl", "level": 0.9, "pan": 0.0,
            "params": {"2": 0.1},
            "notes": [[0, 48, 100, 0.5], {"row": 8, "midi": 60, "bank": 7, "lock": {"1": 0.0}}]}]}
```

The fields and their limits:
- tempo 40–240 bpm, 1–64 rows and 1–8 loops, capped at 60 seconds;
- rate and swing;
- up to 8 lanes, each with a level (at most 1.25), pan, delay and effect sends, and parameters by index;
- notes as `[row, midi, velocity, gate]`, or as objects carrying per-note parameter locks, sample bank, retrigger and
  chance;
- optional automation.

The validator turns every mistake into a plain sentence. "level must be between 0 and 1.25, got 1.5" is typical. Of
the 141 takes rejected, the commonest causes were:
- a parameter out of range (35);
- a level out of range (31);
- an unknown field (31);
- a malformed note (11).

### What the model hears

Each take comes back as text, with the audio tokens in place of a placeholder:

- **One sentence from the ears.** Every listen is a fresh, single-sound request, and its words are passed back as text.
  Inside one long conversation the model described its first sound and then repeated that sentence for every later one.
- **Level:** peak, RMS and crest factor.
- **Spectrum:** energy shares in five bands (sub below 60 Hz, low, low-mid, high, and air above 8 kHz), the spectral
  centroid and onsets per second.
- **Stereo:** a width figure, the left–right balance, and whether the lows are narrower than the highs.
- **Flags:** for example, that the take does not use the machine being studied.

### What lasts

- **The lessons page:** one short lesson per topic, which the model rewrites at will. Every new conversation opens with
  it.
- **The log:** every take, with its etude, measurements and the ears' words. It is training material for the next ears.
- **Zap's checkpoints:** a later run can resume the same conversation.

## How practice is organised

Practice runs in **studies** of 10 minutes. Each study takes one machine, the least-known first, together with one
technique from a rotation (swing and timing, retrigger and chance, sends, and so on). The study brief says:

1. Play it alone first: low, middle and high. Then take its parameters one at a time, low against high.
2. Practise the technique.
3. Only then set it against one or two other voices and place it in the stereo field.
4. Write the lesson before the study ends.

The room's stereo rule is that the lows sit nearer the centre than the highs, with no hard panning. Each take's report
flags a mix that breaks it.

## What went wrong, and what each failure changed

Each row is a failure seen in real sessions and the change it led to. Most of the changes move a decision out of the
model and into the harness.

| What happened | Change |
|---|---|
| In the first long run (about 440 takes), the model played one etude 98 times in a row and stopped using `zap`. The conversation grew to 102,000 tokens, and the GPU ran out of memory. | The room refuses the same etude twice running. A conversation over 48,000 active tokens, or one stuck on one request, closes, and a new one opens from the lessons page. |
| Its notebook became a log of mix numbers: 198 entries and 44 KB, almost no general lessons. Kick and percussion were in 98% of takes, and nearly every take was at 120 bpm. | Studies, one machine and one technique at a time, plus the lessons page with its 800-character limit. |
| The ears heard nearly everything as "sub-heavy", and the bias leaked into lessons. One machine was called sub-heavy although it measured 1% sub. | Ears version 4, trained on the room's own takes (below). Measurements sit beside the ears' words in every report. |
| A sweep of every knob showed that the FM and sampler machines ignored most of their parameters, so lessons about them were lessons about nothing. | Fixed in Leviathan (pull request 228). The study briefs for those machines said which knobs had changed. |
| After the fix, the model's final lessons dropped or contradicted findings from its own takes. Early takes had been released from its memory by then. | At the end of each study the room lists the model's own takes of that machine alone, as measured, and asks it to check the lesson against them. |
| Given that list, it credited stacked changes to the last knob moved. It reported "Cutoff 0.9 gives 1,657 Hz", but FmIndex was also at 0.9 in that take. Alone, Cutoff 0.9 made the machine 14 dB quieter and moved its centroid only from 238 to 504 Hz. | Each line now says what changed from the take before. When knobs were moved together, the list says so and asks for one-knob comparisons. |
| After four sampler takes it wrote a lesson and, told only "carry on practising", spent the rest of the study on other machines. | A quiet model is told the study's machine, the minutes left and the knobs it has not yet moved on that machine alone. |
| With that reminder, the model stayed on the sampler for all 49 takes, one knob at a time. Then it declared the study complete after about 5 minutes and answered "done" to every reminder. The session hit its idle limit, so the takes list was never shown and the final lesson kept stale numbers. | A model that stops playing twice running is taken at its word: the study ends, the takes list is shown, and the next study begins. |
| That rule then ended a study the model had not finished. When the model calls `zap` and then means to play, its turn ends after the zap. Zap handles that call inside its own worker, so the room never sees it and counted the turn as silence. The model, for its part, believed its play had been "interrupted". | A turn that ends on a zap is not counted as silence. The model is told that nothing was interrupted and that it should make its next call. Not yet tested in a session. |

An example line from the takes list, as the model now sees it:

```
- take 1959 [vs take 1958: Cutoff 0.1 -> 0.9]: Cutoff 0.9, notes 2 at 48-60, level 0.9, bank 7, gate 1
  -> RMS -38.5 dBFS, centroid 2294 Hz, crest 25.4 dB, sub 6%, highs 44%
```

### The latest session

Session 28 ran with the studies above in place: 107 takes in 23 minutes, 102 of them rendered.

| Study | Takes | Using the study's machine | Ended |
|---|---|---|---|
| Sampler | 29 | 29 (28 alone) | the model said it was done, 4.9 minutes early |
| FM | 24 | 24 (22 alone) | the model said it was done, 4.6 minutes early |
| Ion | 34 | 34 (33 alone) | the model said it was done, 2.5 minutes early |
| OTIS Transwave | 20 | 20 (all alone) | the model said it was done, 6.0 minutes early |
| Sub bass | 0 | — | wrongly ended: the model's turns ended on zaps |

The next study ended the same way, and the session closed after 23 of its 30 minutes. That is the last failure in the
table above.

The lessons it wrote after reading its takes list match the takes:
- **Sampler:** the lesson from the session before called ChipClk and LpStart inert and gave stale Decay and Cutoff
  figures. The new one says:
  - Decay 0.1 is near silence;
  - Cutoff runs from 329 to 1,803 Hz;
  - ChipClk at 0 darkens the sound (centroid 1,367 to 1,103 Hz);
  - LpStart at its top is much quieter.
  The takes show all four.
- **FM:** each figure in the lesson now comes from a take that moved one knob alone. Algorithm 0 alone gives 591 Hz;
  the earlier lesson credited it with 8,255 Hz from a take with two other knobs raised.
- **Ion:** it found that the Filter knob darkens the sound as it rises, from 1,756 Hz at 0.1 to 464 Hz at 0.9. It
  noted this as "opposite of intuition".

Two habits remain:
- **Old wording survives.** The ears' old word "sub-heavy" still opens the Ion and FM lessons, for machines measured at
  9% sub or less.
- **Studies end early.** It ended every study early once each knob had been moved once.

## Ears, version 4

The ears in the earlier record (version 3) were trained on public music and on labelled mix problems. Version 4
continued from them on the room's own takes, holding four machines out for testing. Validation loss fell from 1.20 to
0.88 over 3,000 steps.

| Measure | Version 4 | Comparison |
|---|---|---|
| Low end, held-out machines | 0.60 | 0.55 always giving the commonest answer |
| Top end, held-out machines | 0.75 | 0.50 always giving the commonest answer |
| Stereo width | 0.42 | at chance; the encoder takes mono audio |
| Low end, real music | 0.68 | 0.70 for version 3 |
| Top end, real music | 0.53 | 0.62 for version 3 |
| Free descriptions naming the low end correctly | 33 of 42 | |
| Balanced highs described as dark | 15 of 16 | |
| Practice wording leaking into descriptions of real music | 0 of 20 | |

It hears the room's sounds better and real music's top end worse. The target for the low end on held-out machines was
0.15 above the commonest answer, and it was missed. Version 4 is in use because version 3 called nearly
everything the room played sub-heavy, and version 4 names the low end of the room's sounds correctly in 33 of 42
descriptions. The measurements stay in every report because the ears are still coarse.

## The knob atlas

A script swept every parameter of 32 machines (256 parameters) from 0 to 1 in 9 steps. Each sweep ran in six
contexts: three note patterns with the other parameters at their defaults, and three with them at random values. It
then measured each render.
- **57 parameters showed no measurable effect** in those contexts, and no render failed.
- **Many of the 57 are placeholders.** Several machines have four "Aux" slots that nothing reads. The page says so
  plainly, so the model stops studying them.
- **Two engines needed a fix.** The FM machine and the extended sampler ignored most of their knobs. After
  [pull request 228](https://github.com/JosiahAlanLee/Leviathan/pull/228), the knobs act on those engines and are
  neutral at their defaults. Two FM knobs, operator 4 feedback and detune, still measured almost no change in the room's
  plain-note takes. Their effect may lie outside what these measures capture, or it may not be there.

This came from the practice itself. The model's lessons kept saying knobs did "little or nothing", and the sweep
confirmed it.

## What this suggests for software work

The practice room and the test-writing queue below share one shape. A small model is given:
- a narrow task;
- one tool that runs the work and returns measurements, not opinions;
- a harness that holds the plan and the evidence;
- a person who decides what lands.

### What is already running

A job queue keeps the same model busy on this repository between practice sessions.

- **One worktree and branch per job.** Each job starts from a fresh `main`. The model gets five tools: list, read and
  write files, `run_check`, and `finish`. It has no shell and no network.
- **`run_check` runs the repository's gate.** That is a no_std check of the core and DSP crates, a build of every target
  and the full test suite, with zero warnings allowed. It runs offline under the macOS sandbox, with writes allowed only
  inside the job folder. The model reads the output and fixes its work.
- **When the backlog is empty, the queue writes its own brief.** It counts tests per module and picks the least-tested
  one, for example: *"crates/leviathan-dsp/src/spec.rs: 0 tests in 457 lines"*.
- **A diff is published only if** the gate passes, the model called `finish`, and, for a tests-only brief, every changed
  line sits inside a test module or a `tests/` folder. Published work goes out as a **draft** pull request, and the
  queue pauses while five are open, so review never piles up.

**Results since 24 November 2026:**

| | Count |
|---|---|
| Job runs | 121 |
| Draft pull requests opened | 81 |
| Merged by the owner | 77 (about 9,800 added lines; median 116 per pull request) |
| Closed unmerged | 3 |
| Still open | 1 (tests for the newest module, opened while this was written) |
| Runs that did not publish | 39 |
| Runs that passed but could not be pushed | 1 |

Of the 39 runs that did not publish:

| Reason | Runs |
|---|---|
| Reached the 60-round limit | 18 |
| Stopped by the scope check: a tests-only job changed code outside the test modules | 9 |
| Server errors | 5 |
| Ended without calling `finish` | 3 |
| Timed out | 2 |
| Made no changes | 2 |

Two of the runs that reached the round limit had also changed code outside the test modules. Every unpublished run is
kept locally with its reasons.

### Lessons from the practice room that carry over

1. **Put measured evidence in front of the model when it writes conclusions.** The model's summaries drift from its own
   results. A lesson written from memory said a knob was inert when its takes showed an 11 dB change between its low and
   high settings. In code, before a model writes notes or a pull request description, show it the actual test and
   benchmark output from its own runs.
2. **Show what changed between attempts.** When the model changed several things at once, it credited the result to the
   last change. A table of runs, each marked with what differed from the one before, fixed the attribution. The same
   applies to a model changing three things and rerunning a test.
3. **Let the harness hold the plan.** "Carry on" let the model wander off. A reminder that named the seven knobs it had
   not yet tried kept it on task. A queue can do the same with a list of uncovered functions or still-failing tests, kept by the harness,
   not the model.
4. **Treat "done" as a handover, not an ending, and be sure it really is "done".** When the model says it has finished,
   run the check, show the evidence and give it the next task. Nudging it again only produces more "done". The queue's
   `finish` tool and final gate do this. Make sure the harness sees every action, too: a call handled by middleware the
   harness could not see looked exactly like a model that had stopped.
5. **Keep judgements stateless.** Hearing degraded within one long conversation, so each listen became a fresh request.
   A review of a diff is the same kind of judgement and should start from a clean context, not from the conversation
   that wrote it.
6. **Cap the context, and refuse repeats.** Limits on tokens, rounds and identical actions turned the worst failure, 98
   identical takes ending in a crash, into a restart from the lessons page.
7. **Keep memory short, per topic, and replaceable.** Lessons of at most 800 characters, which the model rewrites from
   evidence and in which wrong claims are dropped, were more useful than a growing notebook. Per-module notes, rewritten
   after each job from that job's results, are the code equivalent.
8. **Exploration finds bugs in the system under test.** Practising the instrument exposed knobs that did nothing. A
   model studying a module by calling it, one argument at a time, will find dead parameters and surprising edges in the
   same way. The atlas is a sweep test.
9. **Keep the person at the gate.** Draft pull requests only, a scope check on every diff, a cap on open reviews, and
   the owner merges. The scope check alone stopped 11 diffs that strayed outside a tests-only brief. That kept 121
   unattended runs safe to leave running.

### A next step for code

The queue's jobs start cold today. Each one reads the brief and the repository and knows nothing from earlier jobs. A
practice room for code would study one module at a time:
- calling it through small tests;
- reading the measured results;
- keeping a lesson per module in the model's own words, rewritten only from evidence.

Later briefs for that module would open with its lesson. This is a proposal, not a result. The question to measure is
whether jobs on studied modules pass the gate in fewer rounds than jobs on modules that were never studied.

## Limits

- **Two days of practice is short.** Whether a player's feel builds up over weeks is the real question, and it is not
  yet answered.
- **The judges are measurements, the ears and one listener.** The ears are coarse, hear in mono, and call balanced highs
  dark.
- **Lessons are still uneven.** The changes above make the evidence hard to miss; they do not make the model read it
  well.
- **Most numbers come from single runs** on one machine and one model.
- **The ears cannot be replicated exactly.** Their adapters are not published, so anyone rerunning the room gets the
  measurements but not the ears' sentences.

## Where things are

| What | Where |
|---|---|
| The room and queue scripts, the practice log (5,836 events), every lesson, the knob atlas and the queue's record | [`tools/inkling-practice/`](../tools/inkling-practice/README.md), which also explains how to run them and re-render a take |
| The instrument, its manual and the guide to writing projects | This repository; see [Writing projects as an agent](WRITING_PROJECTS.md) |
| The ears' code and process records | [HydraPy_Diffusion](https://github.com/JosiahAlanLee/HydraPy_Diffusion), `pipeline/ears/` |
| Zap | [tkellogg/zap](https://github.com/tkellogg/zap) |
| The model | [Inkling 2 Mini](https://huggingface.co/thinkingmachines/Inkling-2-Mini) |

Not published: the audio, which the etudes rebuild except for takes that use the sample pack; the 16-sample pack itself;
and the ears adapters. Version 3 was trained partly on private recordings, and version 4 continued from it. Every take
in the log that does not use the pack can be rebuilt: Leviathan renders the same etude to the same audio, and three
takes re-rendered from the published log matched their logged measurements exactly.
