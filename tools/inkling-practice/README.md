# Inkling practice room and test queue

The code and data behind [Practice: a local language model learns an instrument by playing it](../../docs/INKLING_PRACTICE.md).
Two harnesses run [Inkling 2 Mini](https://huggingface.co/thinkingmachines/Inkling-2-Mini) on Leviathan:

- **The practice room:** the model plays Leviathan in short studies, hears each take and keeps a lessons page.
- **The test queue:** the model writes tests for this repository in sandboxed worktrees and publishes draft pull
  requests.

These are the scripts that produced the data below. Home paths have been replaced by settings. Two job kinds unrelated
to Leviathan were removed from the queue. One switch was added for this publication: `EARS_ADAPTER=none`.

## What is here

| Path | What it is |
|---|---|
| `room/practice.py` | The driver. It runs the conversation through Zap, gives the model its tools (`play`, `manual`, `learn`, `recall`, `note`), runs studies, keeps the log, and shows the takes list at the end of each study. |
| `room/etude.py` | The etude format and its validator, the player's manual, and the build from an etude to a full project to a WAV. It also builds the Patch Studio graph that plays Coda Vowel from a lane (see [Coda Vowel](#coda-vowel)). |
| `room/hear.py` | The measurements of each take (levels, five energy bands, centroid, onsets, stereo width), and the ears: MERT features and the adapter's 32 audio tokens. |
| `room/zap_ears.py` | A Zap worker that writes a take's audio tokens into the model's input in place of 32 placeholder words. |
| `room/patch-catalog.json` | Every Patch Studio module: its saved settings, as the palette adds it, and its ports. This is the output of `leviathan-app --catalog --section patch`. The room asks the binary first and uses this file when the build has no such section. |
| `room/atlas.py` | The knob atlas: sweeps every parameter of every machine and measures what changes. |
| `room/long_session.sh` | A long run: restarts the driver when a session ends early. |
| `queue/inkling_queue.py` | The queue. It runs one brief at a time, writes a test-coverage brief for the least-tested module when it has none, and opens a draft pull request when a job passes. |
| `queue/run_job.py` | Runs one job through the model. The tools are list, read and write files, `run_check` and `finish`; there is no shell and no network. The checks run under `sandbox-exec`. |
| `queue/leviathan-job` | Creates the worktree and branch for one job and runs it. |
| `queue/gpu_turn.sh` | Gives a command the GPU to itself: pauses the queue, waits for a running job, and unloads the model. |
| `data/` | The record: see [Data](#data). |

## What you need

- An Apple Silicon Mac. The data came from an M4 Max with 36 GB.
- [oMLX](https://github.com/jundot/omlx) serving Inkling 2 Mini (4-bit). The queue talks to it at `OMLX_URL`.
- For the room: a checkout of [Zap](https://github.com/tkellogg/zap) and its runtime, as Zap's README describes.
- A clone of this repository built with `cargo build --release`, for rendering. The queue needs another clone, used only
  for worktrees, plus `gh` signed in and the Rust toolchain.
- Python 3 virtual environments:
  - `room/.venv` with `numpy scipy soundfile`. With ears, it also needs `torch transformers safetensors`; MERT-v1-330M
    downloads on first use.
  - `queue/.venv`, which needs only the standard library.

## Settings

| Variable | Default | What it is |
|---|---|---|
| `LEVIATHAN_RENDER` | `~/leviathan-render` | The clone the room renders with (`target/release/leviathan-app`). |
| `ZAP_DIR` | `~/zap` | The Zap checkout. |
| `INKLING_RUNTIME` | `~/Library/Application Support/Zap` | Zap's runtime folder. |
| `EARS_ADAPTER` | `~/ears/adapter_v4` | The ears adapter folder (`adapter.safetensors`, `mert_norm.npz`), or `none` for measurements only. |
| `INKLING_PACK_PROJECT`, `INKLING_PACK_INFO` | `~/inkling-pack/…` | The 16-sample pack for `"pack": true` etudes (not published). |
| `PRACTICE_STUDY_MIN`, `PRACTICE_MAX_ACTIVE` | 10, 48000 | Minutes per study, and the active-token limit before a new conversation. |
| `OMLX_URL`, `INKLING_MODEL` | `http://127.0.0.1:11434`, `Inkling-2-Mini-oQ4e-mtp` | The model server and the model's name on it. |
| `INKLING_QUEUE_DIR` | `queue/state` | The queue's state: `STATE.md`, `daemon.log`, `PAUSE`, and briefs in `leviathan/pending/`. |
| `INKLING_WORKTREES`, `LEVIATHAN_REPO`, `LEVIATHAN_GH_REPO` | `~/inkling-worktrees`, `~/Leviathan`, this repository | Where job worktrees go, the clone they come from, and where pull requests open. |
| `INKLING_CARGO_TARGET`, `INKLING_GPU_LOCK` | under `~/.cache/` | A shared Cargo target for jobs, and the GPU lock file. |

## Running

A practice session:

```bash
cd tools/inkling-practice/room
../queue/gpu_turn.sh python3 practice.py --minutes 30 --fresh --studies smpl,fm4,ion
```

- `--fresh` starts a new conversation from the lessons page.
- `--studies` sets the first studies, in order. A machine followed by `:play` (for example `coda:play`) makes it a
  playing study: the model plays the machine as a voice instead of sweeping its knobs, and writes what it found under
  the lesson topic "<machine> exchanges". Its knob lesson is left as it is.
- A lesson is capped at 800 characters. A longer one is cut at the last whole sentence (not at "e.g." or "i.e."), and
  the model is told where its lesson now ends.
- `touch room/STOP` closes a session at the next turn.
- The room keeps its state in `room/room/`: `log.jsonl`, `LESSONS.md`, `lessons-history.jsonl`, `session.json`, the
  spool and the takes.

The knob atlas (it needs no model):

```bash
python3 atlas.py --help
```

The queue:

```bash
python3 tools/inkling-practice/queue/inkling_queue.py
```

- It runs until stopped. Creating `PAUSE` in its state folder pauses it.
- A brief is Markdown with a small header (`slug`, `title`, `scope: tests | code`, `base`). The format is in
  `inkling_queue.py`'s docstring.

### Beyond the lanes

The model has the whole instrument, not only the eight lanes:

- **`"patch"`:** a Patch Studio graph of nodes and cables.
  - Any of the 56 module types can be used. A node gives only the settings it changes; the rest keep the palette's.
  - A lane's notes can play a synthesis module through `lane_pitch` and `lane_gate`.
  - A lane's audio can run through effect modules and return to a lane, or go straight to the master.
  - The room checks every cable's endpoints and signal kinds before Leviathan sees the graph.
  - `manual("patch")` lists the modules and `manual("patch:<type>")` shows one.
- **`"song"`:** up to 16 sections, each with its own rows, rate, swing, automation and notes by lane, played in a chain of up to 64. The take renders with `--chain`, and `manual("song")` describes it.
- **`"insert"` on a lane:** chorus, phaser or ring mod. `manual("fx")` covers the routing: sends, inserts, the delay, the BEND, the master send and Patch Studio.
- **Documents:** `manual("doc:<NAME>@<offset>")` reads long ones in 6,000-character parts.

### Coda Vowel

Coda Vowel is a Patch Studio module, not a lane machine. The room offers it as the machine `coda`: the lane's notes
drive the module (pitch, strike, velocity) through a Patch Studio graph, and the module's sound, raised 15 dB by a VCA,
replaces the lane's own voice. Those nodes are added after the model's own `"patch"` nodes. All 17 of the module's settings are knobs (0-16), and Profile and Rhythm pick from
lists. A coda lane can also name another, non-coda lane in `"excite"`: that lane's audio goes into the module's
Excite input. A take holds at most two coda lanes, and per-note locks do not reach them. `manual("coda")` has the
details.

## Data

| File | What it holds |
|---|---|
| `data/practice-log.jsonl.gz` | Every event of sessions 1 to 31 (12–13 December 2026), one JSON object per line: 6,498 rows. |
| `data/lessons-history.jsonl.gz` | Every lesson the model wrote, in order (185), and 2 rows marked `restored`: after session 31 the "coda" lesson was restored to a version that keeps to the knobs, and a version of its exchange findings became "coda exchanges". |
| `data/LESSONS.md` | The lessons page as it stood after session 31 and those two restorations. |
| `data/atlas.json.gz`, `data/ATLAS.md` | The knob atlas: 32 machines, 256 parameters, 6 contexts each. |
| `data/queue-runs.jsonl` | The queue's record since 24 November 2026: generated briefs, job runs, published pull requests, and failures with their reasons. |

Each row of the practice log has a `kind`, a `session` and a time `t` (Unix seconds):

| `kind` | Rows | Fields |
|---|---|---|
| `play` | 2,311 | `take`, `etude` (the model's request), `ok`, `error`, `profile` (the measurements), `lanes`, `ears_mid` (the ears' sentence), `flags`, `study`, `on_study` |
| `say` | 3,038 | `text` and `reasoning`: the model's own words each turn |
| `learn` | 185 | `topic`, `text`: a lesson as written |
| `study`, `study_done` | 39, 10 | The study's `machine`, its number `n` and `technique`, and `play` for a playing study; `minutes_left` when the model ended it early |
| `memory`, `end` | 406, 21 | Active tokens and `zap` count; the session's totals |
| `note`, `manual`, `recall`, `repeat`, `roll` | 236, 161, 18, 67, 6 | Notebook entries, manual and lesson lookups, refused repeats, and conversations closed on purpose |

**Re-rendering a take.** Leviathan renders the same etude to the same audio. Sessions 1 to 24 used commit `f92c352`,
sessions 25 to 28 used `2008b3a`, and sessions 29 to 31 used `9ad1aa3`. Those three sessions played Coda Vowel's first
version, with the room's coda knobs 0-7 only. Coda Vowel 2 came later and sounds different, so their 123 coda takes
need `9ad1aa3` and the room as it stood then. The room now renders at `350f880`, which adds the GENDYN lane machine
and the Aggregate, GENDYN, ESQ-1 component, Waveset and Tau Transform modules. With a clone at the right commit:

```python
import gzip, json, sys
sys.path.insert(0, "tools/inkling-practice/room")
import etude, hear
rows = [json.loads(l) for l in gzip.open("tools/inkling-practice/data/practice-log.jsonl.gz", "rt")]
take = next(r for r in rows if r["kind"] == "play" and r.get("take") == 2050)
out = etude.render(take["etude"], "take-2050")      # needs LEVIATHAN_RENDER
print(hear.profile(out["wav"]), take["profile"])
```

Three takes re-rendered this way at `2008b3a`, from the FM, Ion and OTIS machines, matched their logged measurements
exactly. Takes with `"pack": true` need the sample pack.

## Not included

- **Audio and MERT features.** The etudes rebuild every take except those that use the sample pack.
- **The ears adapters.** Version 3 was trained partly on private recordings, and version 4 continued from it. The
  recipe and the scripts for earlier versions, trained on public data, are in
  [HydraPy_Diffusion](https://github.com/JosiahAlanLee/HydraPy_Diffusion) under `pipeline/ears/`. With
  `EARS_ADAPTER=none` the room runs on measurements alone. Every session in `data/` ran with ears.
- **The 16-sample pack.** The samples were generated with Musika.
- **Zap checkpoints, session state and worker logs.**
