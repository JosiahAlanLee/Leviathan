#!/usr/bin/env python3
"""The practice room: Inkling plays Leviathan, hears each take inside its own Zap session, and keeps a notebook.

    ../queue/gpu_turn.sh python3 practice.py --minutes 30                  (continues the room's session)
    ../queue/gpu_turn.sh python3 practice.py --minutes 30 --fresh          (new conversation, same notebook)
    touch ROOM/STOP                                                        (asks a running session to close)
    ../queue/gpu_turn.sh zsh long_session.sh 180                           (a long run: restarts the driver if a session
                                                                            ends early; touch ROOM/STOP_ALL ends it)

One conversation lives in ROOM/session.json and in Zap's checkpoints, so a later run carries on where this one
stopped. The model's tools: play (render an etude and hear it), manual, learn, recall, note. Zap's own zap tool is
handled inside the worker. Everything played is logged to ROOM/log.jsonl (the material for a later adapter).

Practice runs in studies (STUDY_MIN minutes each): one machine to get to know, least-known first, and one technique.
What lasts is the lessons page (ROOM/LESSONS.md, one lesson per topic, rewritten by the player with learn); it opens
every new conversation. NOTEBOOK.md is a scratch log.
"""
import argparse, collections, hashlib, json, os, re, shutil, signal, socket, subprocess, sys, time
from pathlib import Path
from urllib.error import HTTPError, URLError
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import etude                                                     # noqa: E402

ZAP = Path(os.environ.get("ZAP_DIR", str(Path.home() / "zap")))         # a checkout of github.com/tkellogg/zap
RUNTIME = Path(os.environ.get("INKLING_RUNTIME", str(Path.home() / "Library/Application Support/Zap")))
# Ears v4 (trained on the room's own takes), since 2026-12-13. The weights are not published; see README.md.
ADAPTER = Path(os.environ.get("EARS_ADAPTER", str(Path.home() / "ears/adapter_v4")))
EARS_ON = os.environ.get("EARS_ADAPTER") != "none"               # EARS_ADAPTER=none: measurements only (added for publication)
MODEL = "inkling-2-mini:zap"
SOUND = " sound" * 32
KEEP_WAVS = 40
REPEATS = 1                                                      # the same etude may not be played twice running
STUCK = 6                                                        # asked for this many times running: start a new conversation
MAX_ACTIVE = int(os.environ.get("PRACTICE_MAX_ACTIVE", 48000))   # tokens in the conversation; beyond it, a new one starts.
# (On 2026-12-13 a conversation that stopped zapping grew to 102,488 tokens and the Mac's GPU ran out of memory.)
STUDY_MIN = float(os.environ.get("PRACTICE_STUDY_MIN", 10))      # minutes on one machine before the next study
LESSON_MAX = 800                                                 # characters in one lesson
SILENT = {"okit", "droid_granular", "droid_imprint"}             # silent with plain notes on this build: not studied
FORCED = []                                                      # --studies: machines to study next, in this order
# Leviathan PR 228 (13 December) made these knobs work; lessons from before then were written when they did nothing.
UPDATED = {"fm4": "all eight of its knobs", "smpl": "Decay, ChipClk, LpStart, LpWindow, LpScan and Mode/Bit"}
UPDATED_AT = 1797193535                                          # the render clone rebuilt with PR 228 (13 December)
TECHNIQUES = [
    ("tempo and length", 'a tempo well away from 120 ("bpm" between 70 and 170) and a longer pattern ("rows": 32), so a phrase has room'),
    ("velocity and gate", "accents and note lengths: the same notes with velocities from 40 to 127 and gates from 0.1 to 1.0"),
    ("parameter locks", 'per-note parameter locks: a note written {"row": 4, "midi": 48, "lock": {"2": 0.9}} changes parameter 2 for that note only'),
    ("melody", "a phrase of five or more different pitches across at least an octave, and the low register against the high"),
    ("swing and timing", '"swing" between 0.5 and 0.75, and "rate" (Half, OneX, TwoX), each heard against the straight version'),
    ("retrig and chance", 'per-note "retrig" (repeats inside the row) and "prob" (0-100, the chance that the note plays)'),
    ("sends", '"delay_send" and "fx_send" on this lane for depth, and where it sits with "pan"; see manual("stereo")'),
    ("automation", 'the pattern\'s "automation" row, for example {"z": 0.2, "roll": 0.0, "feedback": 0.4}; manual("controls") says what each does'),
    ("effects routing", 'an "insert" on this lane (chorus, phaser, ring_mod), the delay against the BEND, and the BEND\'s settings; see manual("fx")'),
    ("Patch Studio", 'this lane\'s sound through a Patch Studio module (delay, drive, seance, dac_stage, crt_speaker...) and back, or a '
                     'Patch Studio synth module played by this lane\'s notes; see manual("patch")'),
    ("song", 'two or three sections in a chain, with this machine carrying the change between them; see manual("song")'),
]

SYSTEM = """You can hear. Every take you play is listened to afresh, on its own, and what your ears heard comes back in words on the "Ears" line of the result.{SIDES}

You are Inkling, and this is your practice room for Leviathan, a tracker synthesizer with many sound machines. Nobody is waiting for a finished track. The aim is a player's feel for the instrument: to know, before you play, what a machine, a setting, a register or a combination will sound like.

How to practise:
- You work in studies of a few minutes. Each study gives you one machine to get to know and one technique to try. Stay with that machine: alone first, then with other voices. Do not go back to a mix you already know.
- play renders a few bars and you hear them. A take costs about a second, so play often and change one thing at a time.
- Every play needs "expect": one line saying what you think you will hear. Afterwards, say in a line whether you were right. Surprises are the valuable part.
- manual is the instrument's manual: manual("etude") for the format, manual("machines") for the list, manual("west") for one machine.
- learn(topic, text) writes your lesson on a topic: a machine's slug, or a subject such as "stereo", "mixing" or "rhythm". It replaces what you wrote on that topic before, so a lesson is your best current understanding, in at most 800 characters. Write it as one player would tell another: what the machine is for, what it sounds like to your ears, what each parameter that matters does to the sound, what surprised you. No take numbers and no lists of levels: every take is logged for you already.
- recall() shows your lessons page, recall("west") one lesson. The lessons page is the only thing that lasts between conversations and survives your own cleanup; it is given back to you whenever a new conversation starts.
- note is a scratch log for anything else you want to keep.
- Your working memory is limited. When it fills, zap old takes whose lesson you have written.

The whole instrument is yours, not only the lanes: Patch Studio, a modular graph of over fifty modules (synthesis modules your lanes' notes can play, and effects any lane can run through), see manual("patch"); songs of several sections in a chain, see manual("song"); and the effects routing (sends, lane inserts, the delay and the BEND), see manual("fx"). Reach for them whenever a study or an idea calls for them.

Leviathan is a stereo instrument, but every voice starts in the centre: with all lanes at pan 0 and no sends, a take is mono. Placing voices left and right and giving them space is part of playing it, so practise that too; see manual("stereo"). The taste to play to: the low end has a bit more mono presence than the top, so lows stay near the centre and the highs carry the width; and no hard panning, so keep pans within about -0.4 to +0.4.

Your hearing is real but coarse: trust it for weight, brightness, grit and mood, and use the numbers for exact levels, balance and placement. Your ears take in left and right together, so they do not tell you where a voice sits: the Stereo line and the lane placements do."""
SIDES_ON = (" A stereo take gets two lines: the mid (left plus right, what a single speaker would play) and the sides alone "
            "(left minus right, only what sits off-centre). The ears are coarser on the sides.")

EARS = ("You can hear. Music in the user's message reaches you directly as sound, and you listen to it. "
        "Answer from what you hear, briefly and concretely.")

TOOLS = [
    {"type": "function", "name": "play",
     "description": "Render an etude on Leviathan and hear it. Returns the sound and measurements of it.",
     "parameters": {"type": "object", "properties": {
         "expect": {"type": "string", "description": "One line: what you expect to hear."},
         "etude": {"type": "object", "description": 'The etude; see manual("etude").'}},
         "required": ["expect", "etude"]}},
    {"type": "function", "name": "manual",
     "description": 'Read the instrument manual. Topics: "" (index), etude, machines, a machine slug, pack, quirks, '
                    "stereo, limits, enums, fx, morph, optical, controls, controls:<group>, writing, docs, doc:<NAME>.",
     "parameters": {"type": "object", "properties": {"topic": {"type": "string"}}, "required": ["topic"]}},
    {"type": "function", "name": "note",
     "description": "Append an entry to your scratch log.",
     "parameters": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
    {"type": "function", "name": "learn",
     "description": "Write your lesson on a topic (a machine's slug, or a subject such as stereo). It replaces your earlier lesson on that topic.",
     "parameters": {"type": "object", "properties": {"topic": {"type": "string"}, "text": {"type": "string"}},
                    "required": ["topic", "text"]}},
    {"type": "function", "name": "recall",
     "description": 'Read your lessons page, or one lesson: recall("west"). recall("notebook") shows your latest scratch notes.',
     "parameters": {"type": "object", "properties": {"topic": {"type": "string"}}}},
]


ABBREV = re.compile(r"(?:^|[\s(\[])(?:e\.g|i\.e|etc|vs|cf|approx|incl|esp|resp)$", re.I)


def sentence_cut(text, limit):
    """The longest run of whole sentences (or ;-clauses) within the limit. A full stop after an
    abbreviation such as e.g. is not a sentence end."""
    ends = [m.end() for m in re.finditer(r"[.;!?](?=\s|$)", text[:limit + 1])
            if m.end() <= limit and not (m.group() == "." and ABBREV.search(text[:m.start()]))]
    if not ends:
        return text[:limit]
    keep = text[:ends[-1]].rstrip()
    return keep[:-1] + "." if keep.endswith(";") else keep


class Room:
    sides = False                                               # also report a listen to the sides alone
    counts = None

    def __init__(self, path):
        self.dir = Path(path).resolve()                         # the Zap worker runs from another folder
        for d in ("takes", "spool", "zap"):
            (self.dir / d).mkdir(parents=True, exist_ok=True)
        self.notebook = self.dir / "NOTEBOOK.md"
        self.session_file = self.dir / "session.json"
        self.s = json.loads(self.session_file.read_text()) if self.session_file.exists() else {
            "chat": None, "response_id": None, "take": 0, "pending": [], "sessions": 0}

    def save(self):
        tmp = self.session_file.with_suffix(".tmp")
        tmp.write_text(json.dumps(self.s, indent=1))
        tmp.replace(self.session_file)

    def log(self, kind, **row):
        with open(self.dir / "log.jsonl", "a") as f:
            f.write(json.dumps({"t": round(time.time(), 1), "session": self.s["sessions"], "kind": kind, **row}) + "\n")

    def notes(self, limit=6000):
        t = self.notebook.read_text() if self.notebook.exists() else ""
        return t if len(t) <= limit else f"[the first {len(t) - limit} characters are left out]\n" + t[-limit:]

    def played(self):
        """How many takes each machine has been in, from the log (and kept up to date by do_play)."""
        if self.counts is None:
            self.counts = collections.Counter()
            if (self.dir / "log.jsonl").exists():
                for line in open(self.dir / "log.jsonl"):
                    try:
                        r = json.loads(line)
                    except ValueError:
                        continue
                    if r.get("kind") == "play" and r.get("ok") and isinstance(r.get("etude"), dict):
                        for ln in r["etude"].get("lanes") or []:
                            if isinstance(ln, dict):
                                self.counts[str(ln.get("machine"))] += 1
        return self.counts

    def lessons(self):
        f = self.dir / "LESSONS.json"
        return json.loads(f.read_text()) if f.exists() else {}

    def topic(self, raw):
        """A machine's slug when the topic names one (by slug, badge or name), else a tidy subject."""
        t = re.sub(r"\s+", " ", str(raw or "")).strip().strip('"\'').lower()
        for slug, m in etude.machines().items():
            if t in (slug, str(m.get("badge", "")).lower(), str(m.get("name", "")).lower()):
                return slug
        return re.sub(r"[^a-z0-9_ -]", "", t)[:30].strip()

    def learn(self, raw, text):
        topic, text = self.topic(raw), re.sub(r"[ \t]+", " ", str(text or "")).strip()
        if not topic:
            return "A lesson needs a topic: a machine's slug, or a subject such as stereo. Nothing was written."
        if len(text) < 40:
            return "That is too short to be a lesson. Say what it is for, what it sounds like and what its parameters do."
        cut = ""
        if len(text) > LESSON_MAX:                               # keep whole sentences inside the limit
            keep = sentence_cut(text, LESSON_MAX)
            cut = (f" It was {len(text)} characters; the first {len(keep)} were kept (the limit is {LESSON_MAX}), "
                   f'so it now ends: "...{keep[-90:]}" Everything after that was lost.')
            text = keep
        all_ = self.lessons()
        old = all_.get(topic)
        all_[topic] = {"text": text, "t": round(time.time(), 1), "session": self.s["sessions"], "take": self.s["take"]}
        tmp = self.dir / "LESSONS.tmp"
        tmp.write_text(json.dumps(all_, indent=1))
        tmp.replace(self.dir / "LESSONS.json")
        with open(self.dir / "lessons-history.jsonl", "a") as f:
            f.write(json.dumps({"topic": topic, **all_[topic]}) + "\n")
        (self.dir / "LESSONS.md").write_text(
            "# Inkling's lessons on Leviathan\n\nWritten by Inkling in the practice room; each lesson replaces its earlier "
            "version (all versions are in lessons-history.jsonl).\n\n" + self.page(10 ** 6) + "\n")
        measures = len(re.findall(r"\b(RMS|peak|crest|centroid|dBFS|Hz|width -?\d)", text, flags=re.I))
        self.log("learn", topic=topic, text=text, replaced=bool(old), measures=measures)
        words = (f" It quotes {measures} measurements. A lesson is better in a player's words (brighter, darker, harder, "
                 "thinner, louder, what your ears said); keep a number only for a setting worth returning to."
                 if measures > 3 else "")
        return (f"Your lesson on {topic} is {'rewritten' if old else 'written'}.{cut}{words} "
                f"The lessons page now covers {len(all_)} topic{'s' if len(all_) != 1 else ''}.")

    def page(self, limit=7000, only=None):
        all_ = self.lessons()
        if only is not None:
            return all_[only]["text"] if only in all_ else ""
        ms = etude.machines()
        order = sorted(all_, key=lambda k: (k in ms, list(ms).index(k) if k in ms else 0, k))   # subjects, then machines
        each = max(120, limit // max(1, len(order)) - 12)
        short = sum(len(all_[k]["text"]) for k in order) + 12 * len(order) > limit
        return "\n".join(f"- {k}: " + (all_[k]["text"] if not short or len(all_[k]["text"]) <= each
                                         else all_[k]["text"][:each] + " …") for k in order)


class Hearing:
    """The MERT + adapter helper (hear.py serve), kept running for the whole session."""

    def __init__(self, log):
        env = dict(os.environ, HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", PYTHONUNBUFFERED="1")
        self.p = subprocess.Popen([str(HERE / ".venv/bin/python"), str(HERE / "hear.py"), "serve", str(ADAPTER)],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True, env=env)
        ready = self._read()
        if not ready.get("ready"):
            raise RuntimeError(f"the hearing helper did not start: {ready}")

    def _read(self):
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError("the hearing helper exited")
            if line.startswith("@@"):
                return json.loads(line[2:])

    def hear(self, wav, tokens, sides=None, keep=None):
        self.p.stdin.write(json.dumps({"wav": str(wav), "tokens": str(tokens), "sides": str(sides) if sides else None,
                                       "keep": str(keep) if keep else None}) + "\n")
        self.p.stdin.flush()
        return self._read()

    def close(self):
        try:
            self.p.stdin.close()
            self.p.wait(timeout=20)
        except Exception:
            self.p.kill()


class Zap:
    def __init__(self, room, log):
        self.run = room.dir / "zap" / f"run-{uuid4().hex[:8]}"
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        env = dict(os.environ, EARS_SPOOL=str(room.dir / "spool"), INKLING_RUNTIME=str(RUNTIME))
        self.p = subprocess.Popen(
            ["bash", "zap/study/performance.sh", str(HERE / "zap_ears.py"), "--runtime", str(RUNTIME), "--web-sessions",
             "--run-dir", str(self.run), "--port", str(self.port), "--checkpoint-dir", str(room.dir / "zap/sessions"),
             "--context-limit", "180224", "--memory-head", "zap/study/results/autonomy/memory-head.npz"],
            cwd=ZAP, env=env, stdout=log, stderr=subprocess.STDOUT)
        self.client = build_opener(ProxyHandler({}))
        self.chat = None
        deadline = time.monotonic() + 180
        try:
            while True:
                if self.p.poll() is not None:
                    raise RuntimeError("the Zap worker exited during startup; see ROOM/worker.log")
                try:
                    if self.call("models")["data"][0]["id"] == MODEL:
                        return
                except (FileNotFoundError, URLError):
                    if time.monotonic() > deadline:
                        raise TimeoutError("waiting for the Zap worker")
                    time.sleep(0.3)
        except BaseException:
            self.close()                                         # never leave a 20 GB worker behind
            raise

    def call(self, path, body=None):
        token = (self.run / "capability").read_text().strip()
        headers = {"Authorization": "Bearer " + token, "X-Inkling-Chat": self.chat or "probe",
                   "Content-Type": "application/json"}
        if body is not None:
            headers["Idempotency-Key"] = uuid4().hex
        req = Request(f"http://127.0.0.1:{self.port}/v1/{path}", None if body is None else json.dumps(body).encode(), headers)
        try:
            with self.client.open(req, timeout=1800) as r:
                return json.load(r)
        except HTTPError as e:
            raise RuntimeError(f"Zap answered {e.code}: {e.read().decode(errors='replace')[:600]}") from None

    def listen(self, path):
        """A fresh listen to one sound on its own, in the form the ears were trained on; returns the ears' words.
        It is stateless (the worker's auxiliary route): nothing is kept, and the practice conversation is untouched.
        The sound is heard under a fixed label ("take 0000" / "sides 0000"): the prompt is then the same for every
        sound, so the same sound gets the same words. With the take number in it, 161 of 183 identical replays had
        been described differently (13 December)."""
        kind = path.name.split("-")[0]
        shutil.copyfile(path, path.with_name(f"{kind}-0000.npy"))
        label = f"{kind} 0000"
        token = (self.run / "capability").read_text().strip()
        body = {"model": MODEL, "reasoning_effort": "none", "temperature": 0, "max_tokens": 120, "messages": [
            {"role": "system", "content": EARS},
            {"role": "user", "content": f"Listen to this music:{SOUND} ({label})\n\nDescribe this sound in one sentence."}]}
        req = Request(f"http://127.0.0.1:{self.port}/v1/chat/completions", json.dumps(body).encode(),
                      {"Authorization": "Bearer " + token, "X-Inkling-Auxiliary": "1", "Content-Type": "application/json"})
        try:
            with self.client.open(req, timeout=600) as r:
                return (json.load(r)["choices"][0]["message"].get("content") or "").strip()
        except (HTTPError, URLError, KeyError, ValueError) as e:
            return f"[the ears gave no answer: {type(e).__name__}]"

    def close(self):
        if self.p.poll() is None:
            self.p.terminate()
            try:
                self.p.wait(timeout=60)
            except subprocess.TimeoutExpired:
                self.p.kill()


def drop_old_conversations(room):
    """A new conversation makes the old ones' Zap checkpoints dead weight (about 1 GB each), and their spooled sounds
    too (the ears' input; each take keeps its features in takes/NNNN/feats.npy). The notebook and log stay."""
    for f in (room.dir / "zap" / "sessions").glob("*.sqlite3*"):
        f.unlink(missing_ok=True)
    for f in (room.dir / "spool").glob("*.npy"):
        f.unlink(missing_ok=True)


def pct(x):
    return f"{100 * x:.0f}%"


def stereo_line(p):
    if p["rms_dbfs"] < -70:
        return "Stereo: too quiet to measure."
    if p.get("mono", p["width_db"] < -80):
        return "Stereo: none. Left and right are identical: this take is mono."
    band = lambda k: "none" if p.get(k) is None else ("centre only" if p[k] < -60 else f"{p[k]:.0f}")
    return (f"Stereo: width {p['width_db']:.0f} dB (sides against centre); by band: low {band('width_low_db')}, "
            f"mid {band('width_mid_db')}, high {band('width_high_db')} dB. Left/right correlation {p['correlation']:+.2f}, "
            f"leans {'right' if p['balance_db'] > 0 else 'left'} by {abs(p['balance_db']):.1f} dB.")


def stereo_flags(p, spec, lane_levels):
    """The owner's stereo taste, as flags on a take: no hard panning; the low end more central than the top."""
    pan = lambda i: float(spec["lanes"][i].get("pan") or 0)
    sounding = [l for l in lane_levels if not l.get("silent")]
    flags = []
    hard = [f"{l['lane']} {l['machine']} at {pan(l['lane']):+.2f}" for l in sounding if abs(pan(l["lane"])) >= 0.5]
    if hard:
        flags.append("Hard panning: " + ", ".join(hard) + " (stay within about -0.4 to +0.4).")
    low = [f"{l['lane']} {l['machine']} at {pan(l['lane']):+.2f}" for l in sounding if l["centroid_hz"] < 150 and abs(pan(l["lane"])) > 0.2]
    if low:
        flags.append("Low voice off-centre: " + ", ".join(low) + " (keep kick, sub and bass near the centre).")
    if p.get("mono") or p["rms_dbfs"] < -70:
        return flags
    lo = p.get("width_low_db")
    upper = [v for v in (p.get("width_mid_db"), p.get("width_high_db")) if v is not None]
    if lo is not None and upper and lo > max(upper) - 3 and lo > -40:      # the widest band above 250 Hz sets the mark
        flags.append(f"The low end is as wide as the rest (low {lo:.0f} dB, widest band above it {max(upper):.0f} dB): "
                     "the lows should sit more in the centre than the highs.")
    if abs(p.get("balance_db", 0)) > 3:
        flags.append(f"The mix is lopsided: {abs(p['balance_db']):.1f} dB louder on the {'right' if p['balance_db'] > 0 else 'left'}.")
    return flags


def do_play(room, hearing, args, zap=None):
    spec, expect = args.get("etude"), str(args.get("expect", "")).strip()
    if isinstance(spec, str):
        try:
            spec = json.loads(spec)
        except ValueError as e:
            return f"The etude is not valid JSON ({e}). Nothing was played."
    if not expect:
        return 'Say what you expect to hear first: play needs "expect". Nothing was played.'
    key = hashlib.sha256(json.dumps(spec, sort_keys=True).encode()).hexdigest()[:16]
    last = room.s.get("repeat") or {}
    same = last.get("n", 0) + 1 if last.get("key") == key else 1
    room.s["repeat"] = {"key": key, "n": same, "take": last.get("take") if same > 1 else None}
    if same > REPEATS:                                           # Leviathan would render the identical sound again
        room.log("repeat", n=same, take=last.get("take"))
        which = f"take {last['take']:04d}" if last.get("take") else "the last one"
        return (f"Nothing was played: this is the same etude as {which}, asked for {same} times running. Leviathan plays "
                "it identically every time, so there is nothing new to hear. Change a machine, a parameter, the notes or "
                'the tempo, or pick a machine you have not played yet from manual("machines").')
    room.s["take"] += 1
    n = room.s["take"]
    if same == 1:
        room.s["repeat"]["take"] = n
    folder = room.dir / "takes" / f"{n:04d}"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "etude.json").write_text(json.dumps({"expect": expect, "etude": spec}, indent=1))
    r = etude.render(spec, folder)
    if not r["ok"]:
        room.log("play", take=n, expect=expect, etude=spec, ok=False, error=r["error"])
        return (f"Take {n:04d} was not played: {r['error']}\nThe shape of an etude: " +
                '{"bpm": 120, "rows": 16, "loops": 2, "lanes": [{"machine": "fm4", "params": {"Cutoff": 0.6}, "level": 0.7, '
                '"pan": 0.3, "delay_send": 0.2, "notes": [[row, midi, velocity, gate], ...]}]}')
    h = hearing.hear(r["wav"], room.dir / "spool" / f"take-{n:04d}.npy", room.dir / "spool" / f"sides-{n:04d}.npy", folder)
    def place(i):
        ln = spec["lanes"][i]
        bits = [f"pan {float(ln['pan']):+.2f}" if ln.get("pan") else "centre"]
        bits += [f"{k} {ln[k]}" for k in ("delay_send", "fx_send") if ln.get(k)]
        return ", ".join(bits)
    lanes = " · ".join(
        f"{l['lane']} {l['machine']} silent" if l.get("silent") else
        f"{l['lane']} {l['machine']} RMS {l['rms_dbfs']} peak {l['peak_dbfs']} dBFS, centroid {l['centroid_hz']} Hz, {place(l['lane'])}"
        for l in r["lane_levels"])
    warn = ("\nWarnings: " + " | ".join(r["warnings"])) if r["warnings"] else ""
    if not h.get("ok"):
        room.log("play", take=n, expect=expect, etude=spec, ok=True, heard=False, error=h.get("error"), lanes=r["lane_levels"])
        return f"Take {n:04d} rendered ({r['seconds']} s) but could not be heard: {h.get('error')}\nLanes: {lanes}{warn}"
    p = h["profile"]
    quiet = " This take is close to silence." if p["rms_dbfs"] < -60 else ""
    ears_mid = ears_side = None
    if EARS_ON and zap is not None and p["rms_dbfs"] > -70:                 # each sound gets a listen of its own
        ears_mid = zap.listen(room.dir / "spool" / f"take-{n:04d}.npy")
        if p.get("sides_heard") and room.sides:
            ears_side = zap.listen(room.dir / "spool" / f"sides-{n:04d}.npy")
    if ears_side:
        ears = f'Ears, mid (left plus right): "{ears_mid}"\nEars, sides alone (left minus right): "{ears_side}"\n'
    else:
        ears = f'Ears: "{ears_mid}"\n' if ears_mid else ""
    flags = stereo_flags(p, spec, r["lane_levels"])
    flag = ("\n" + " ".join(flags)) if flags else ""
    used = [str(ln.get("machine")) for ln in spec["lanes"]]
    room.played().update(used)
    st = room.s.get("study") or {}
    on = (st["machine"] in used) if st else None
    if st and not on:
        flag += f'\n(This take does not use "{st["machine"]}", the machine of this study.)'
    room.log("play", take=n, expect=expect, etude=spec, ok=True, heard=True, profile=p, lanes=r["lane_levels"],
             warnings=r["warnings"], loops=r["loops"], seconds=r["seconds"], flags=flags, ears_mid=ears_mid, ears_side=ears_side,
             study=st.get("machine"), on_study=on)
    for old in sorted((room.dir / "takes").iterdir())[:-KEEP_WAVS]:        # keep the etudes, drop old audio
        for f in ("take.wav", "project.leviathan.json", "probe.json"):
            (old / f).unlink(missing_ok=True)
    opening = f"Listen to this music:{SOUND} (take {n:04d})" if EARS_ON else f"Take {n:04d}"
    return (f"{opening}\n{ears}"
            f"{r['seconds']} s played ({r['loops']} pass{'es' if r['loops'] > 1 else ''}) + {r['tail']} s tail.{quiet} "
            f"Peak {p['peak_dbfs']:.1f} dBFS, RMS {p['rms_dbfs']:.1f} dBFS, crest {p['crest_db']:.1f} dB.\n"
            f"Energy: sub {pct(p['sub'])}, low {pct(p['low'])}, low-mid {pct(p['lowmid'])}, high {pct(p['high'])}, "
            f"air {pct(p['air'])}. Centroid {p['centroid_hz']:.0f} Hz. Onsets {p.get('onsets_per_s', 0)}/s.\n"
            f"{stereo_line(p)}{flag}\nLanes: {lanes}{warn}")


def new_study(room):
    """Pick the least-known machine and the next technique; remember them; return the brief for the player."""
    ms, s = etude.machines(), room.s
    have, plays = room.lessons(), room.played()
    studied = [m for m in s.get("studied", []) if m in ms]
    cands = [m for m in ms if m not in SILENT]
    if all(m in studied for m in cands):
        studied = []                                             # every machine has had a study: go round again
    while FORCED and FORCED[0].split(":")[0] not in ms:
        FORCED.pop(0)
    pick = FORCED.pop(0) if FORCED else None                     # "coda:play": a playing study, not a knob sweep
    slug = pick.split(":")[0] if pick else min(cands, key=lambda m: (m in studied, m in have, plays.get(m, 0)))
    last = s.get("study") or {}
    st = {"n": last.get("n", 0) + 1, "machine": slug, "technique": (last.get("technique", -1) + 1) % len(TECHNIQUES)}
    if pick and pick.endswith(":play"):
        st["play"] = True
    s.update(study=st, studied=studied + [slug])
    room.save()
    room.log("study", **st, plays_before=plays.get(slug, 0))
    print(f"[study] {st['n']}: {slug} ({plays.get(slug, 0)} takes before), technique: {TECHNIQUES[st['technique']][0]}", flush=True)
    return study_text(room, st)


CODA_V2_NOTE = ("\nCoda Vowel was updated on 14 December. Vowel now also opens an air-sac valve: 0 (a) keeps the "
                "full bright click, 1 (i) muffles the top end, so a and i are much further apart than before. Your "
                "lesson was written on the old version: check what it says about tone again. It now also has nine more knobs "
                "(8-16: OffAxis, Shunt, Profile, Coartic, PulseGate, FormantQ, InGain, Spread, Strike) and an excite "
                "input that plays another lane through the whale's head: see manual(\"coda\").")


def play_topic(st):
    """A playing study's findings get their own lesson, so they don't crowd out the knob lesson."""
    return f'{st["machine"]} exchanges'


def play_text(room, st):
    slug, have = st["machine"], room.page(only=st["machine"])
    topic = play_topic(st)
    had = room.page(only=topic)
    return (f'Study {st["n"]}: playing "{slug}". You have about {STUDY_MIN:.0f} minutes.\n'
            "You already know its knobs: your lesson is below. Do not sweep knobs in this study, and do not play it "
            "alone with one note. Play it as a voice, the way whales use it: in exchanges.\n"
            "1. Two coda lanes answering each other. Give them different settings so they are two different speakers "
            "(for example one at Vowel 0 and one at Vowel 1, or different SacLen and Rhythm), and pan them a little "
            "apart, within -0.4 to +0.4. One speaks; the other answers in the gap after the first coda has finished.\n"
            "2. Every strike on a lane uses that lane's knobs; what changes from strike to strike on one lane is the "
            "note's pitch, velocity and timing. So make phrases: let the pitch rise or fall across a lane's strikes, "
            "like intonation in a sentence, and vary how hard each strike is.\n"
            "3. Give the exchange room: 32 to 64 rows, a slower tempo, and codas that do not overlap.\n"
            "4. Try a few kinds of exchange: an echo (the answer copies the call), a contrast (the answer changes "
            "vowel or rhythm), an interruption, a long silence before the answer.\n"
            f'5. Listen for which exchanges sound like a conversation and which sound like a pattern. Write what you '
            f'find as its own lesson with learn("{topic}", ...). Leave your lesson on "{slug}" (the knobs) as it is.'
            + (f"\nYour lesson on its knobs: {have}" if have else "")
            + (CODA_V2_NOTE if slug == "coda" and have else "")
            + (f'\nYour lesson on "{topic}" so far: {had}' if had else ""))


def study_text(room, st):
    if st.get("play"):
        return play_text(room, st)
    slug = st["machine"]
    m = etude.machines()[slug]
    tech = TECHNIQUES[st["technique"]]
    have = room.page(only=slug)
    return (f'Study {st["n"]}: the machine "{slug}" ({m.get("name", slug)}). You have about {STUDY_MIN:.0f} minutes on it.\n'
            f"Its parameters: {', '.join(str(p['idx']) + ' ' + p['label'] for p in m['params'])}.\n"
            "1. Alone first: one lane and nothing else, for example "
            f'{{"bpm": 120, "rows": 16, "loops": 1, "lanes": [{{"machine": "{slug}", "level": 0.9, '
            '"notes": [[0, 48, 100, 0.5], [8, 60, 100, 0.5]]}]}. Play it low, middle and high. Then take its parameters '
            "one at a time, low against high, and listen to what changes.\n"
            f"2. The technique for this study is {tech[0]}: {tech[1]}.\n"
            "3. Only then set it against one or two other voices and place it in the stereo field.\n"
            f'4. Before the study ends, write your lesson with learn("{slug}", ...).'
            + ('\nThis machine plays samples: put "pack": true in the etude to load the 16-sample pack; see manual("pack").'
               " WaveBank picks the sample, and its default (0.5) is bank 8, a bass loop that is almost all sub, so the "
               "filter has little to work on there. Study it on bank 7 (a drum loop) or bank 10 (a full mix): "
               '{"bank": 7} in a note, or WaveBank 0.47. ChipClk acts only below its default (0.42), most at 0, and '
               "is easiest to hear on bright material such as bank 7. A note lasts at most one row, so Mode/Bit's loop "
               "modes only show when the window is shorter than the note: try LpWindow near 0.02 with gate 1.0 at a "
               "slow tempo."
               if slug == "smpl" else "")
            + (('\nThis is a new module, added on 13 December, and nobody has played it in this room. It is a sperm '
                if not room.played().get("coda") else "\nThis is the new module from 13 December. It is a sperm ")
               + "whale's click and vowel, slowed down: read manual(\"coda\") first. Each note strikes it once; Rhythm "
               "decides whether that strike is one click or a whole coda of five or nine clicks, so leave room between "
               "notes (a coda lasts CodaDur seconds). The note's pitch moves the formants, so low, middle and high "
               "matter here too."
               if slug == "coda" else "")
            + (CODA_V2_NOTE if slug == "coda" and have else "")
            + (f"\nThe instrument was updated on 13 December: {UPDATED[slug]} used to do nothing and now work. "
               "Anything you wrote about them before then may be wrong. Test each knob again, low against high, and "
               "rewrite your lesson from what you hear."
               if slug in UPDATED and (room.lessons().get(slug) or {}).get("t", 0) < UPDATED_AT else "")
            + (f"\nYour lesson on it so far: {have}" if have else ""))


def solo_takes(room, st):
    """The ok, measured takes of the study machine alone during this study, oldest first."""
    slug, rows, start = st["machine"], [], None
    for line in open(room.dir / "log.jsonl"):
        try:
            r = json.loads(line)
        except ValueError:
            continue
        if r.get("kind") == "study" and r.get("machine") == slug and r.get("n") == st["n"]:
            start, rows = r["t"], []
        elif start is not None and r.get("kind") == "play" and r.get("ok") and r.get("profile"):
            e = r.get("etude") if isinstance(r.get("etude"), dict) else {}
            if len(e.get("lanes", [])) == 1 and e["lanes"][0].get("machine") == slug:
                rows.append(r)
    seen, out = set(), []
    for r in rows:                                               # replays left out
        key = json.dumps(r["etude"], sort_keys=True)
        if key not in seen:
            seen.add(key)
            out.append(r)
    return out


def take_settings(lane, e, labels):
    """One solo take's settings, by name, in a fixed order; knobs left out are at their defaults."""
    notes = [dict(zip(("row", "midi", "vel", "gate"), n)) if isinstance(n, list) else n for n in lane.get("notes", [])]
    notes = [n for n in notes if isinstance(n, dict)]
    params = lane.get("params") or {}
    if isinstance(params, list):                                   # all 8 as a list: keep the ones off their defaults
        ds = [q["default"] for q in etude.machines().get(lane.get("machine"), {}).get("params", [])]
        params = {str(i): v for i, v in enumerate(params) if i < len(ds) and abs(float(v) - ds[i]) > 0.01}
    out = {labels.get(str(k), str(k)): v for k, v in params.items()}
    pitches = sorted({int(n["midi"]) for n in notes if isinstance(n.get("midi"), (int, float))})
    if pitches:
        out["notes"] = f"{len(notes)} at " + (f"{pitches[0]}-{pitches[-1]}" if len(pitches) > 1 else f"{pitches[0]}")
    for k in ("level", "pan", "delay_send", "fx_send", "excite"):
        if lane.get(k) is not None:
            out[k] = lane[k]
    banks = sorted({n["bank"] for n in notes if "bank" in n})
    if banks:
        out["bank"] = "/".join(map(str, banks))
    locks = sorted({f"{labels.get(str(k), k)} {v}" for n in notes if isinstance(n.get("lock"), dict) for k, v in n["lock"].items()})
    if locks:
        out["locks"] = ", ".join(locks)
    out["gate"] = f"{max(float(n.get('gate', 0.5)) for n in notes):g}" if notes else "none"
    for k, pick in (("retrig", max), ("prob", min), ("len", max)):
        vals = [n[k] for n in notes if isinstance(n.get(k), (int, float))]
        if vals:
            out[k] = pick(vals)
    if e.get("bpm", 120) != 120:
        out["bpm"] = e["bpm"]
    for k in ("rate", "swing"):
        if e.get(k) is not None:
            out[k] = e[k]
    if e.get("automation"):
        out["automation"] = "on"
    return out


def evidence(room, st, limit=40):
    """The player's own takes of the study machine alone during this study, as measured: shown just before the lesson
    is written, so it is written from what was heard rather than from what is left of the conversation. Each line says
    what changed from the take before it, so knobs moved together are not credited to the last one moved."""
    slug = st["machine"]
    labels = {str(q["idx"]): q["label"] for q in etude.machines()[slug]["params"]}
    knobs = set(labels.values())
    out, prev, stacked = [], None, False
    for r in solo_takes(room, st):
        e = r["etude"]
        now = take_settings(e["lanes"][0], e, labels)
        if prev is None:
            diff = ""
        else:
            ch = []
            for k in list(prev[1]) + [k for k in now if k not in prev[1]]:
                if k not in now:
                    ch.append(f"{k} back to default" if k in knobs else f"no {k}")
                elif k not in prev[1]:
                    ch.append(f"+{k} {now[k]}")
                elif now[k] != prev[1][k]:
                    ch.append(f"{k} {prev[1][k]} -> {now[k]}")
            diff = f" [vs take {prev[0]}: {'; '.join(ch) if ch else 'other changes (rhythm or velocity)'}]"
        off = [k for k in now if k in knobs]
        stacked |= len(off) > 1
        q = r["profile"]
        out.append(f"- take {r['take']}{diff}: {', '.join(f'{k} {v}' for k, v in now.items())} -> "
                   f"RMS {q['rms_dbfs']:.1f} dBFS, centroid {q['centroid_hz']:.0f} Hz, crest {q['crest_db']:.1f} dB, "
                   f"sub {q['sub']:.0%}, highs {q['high'] + q['air']:.0%}")
        prev = (r["take"], now)
    if not out:
        return ""
    more = f" (the last {limit} of {len(out)})" if len(out) > limit else ""
    warn = ("Some takes moved more than one knob off its default at once. A result from such a take belongs to all of "
            "those knobs together, not to the last one changed: to learn what one knob does, compare two takes that "
            "differ only in that knob.\n" if stacked else "")
    return (f'Your takes of "{slug}" alone in this study{more}, as measured (replays left out). Knobs not listed are at '
            f"their defaults; the brackets say what changed from the take before.\n"
            + "\n".join(out[-limit:]) + "\n" + warn)


def untried(room, st):
    """The study machine's knobs not yet moved in any solo take of this study."""
    labels = {str(q["idx"]): q["label"] for q in etude.machines()[st["machine"]]["params"]}
    moved = set()
    for r in solo_takes(room, st):
        e = r["etude"]
        moved |= set(take_settings(e["lanes"][0], e, labels))
        for n in e["lanes"][0].get("notes", []):
            if isinstance(n, dict) and isinstance(n.get("lock"), dict):
                moved |= {labels.get(str(k), str(k)) for k in n["lock"]}
    if "bank" in moved:
        moved.add("WaveBank")                                    # a note's bank sets the same control
    return [v for v in labels.values() if v not in moved]


def lesson_ask(room, st):
    """What the room says when a study ends: the evidence, then the lesson."""
    slug = st["machine"]
    if st.get("play"):
        return (f'Write your lesson on "{play_topic(st)}" with learn: what you found by playing "{slug}", which '
                "exchanges sounded like a conversation and which like a pattern, and the settings that made the "
                f'difference. Leave your lesson on "{slug}" (the knobs) as it is.')
    ev = evidence(room, st)
    if ev:
        return (f"{ev}Check your lesson on \"{slug}\" against these takes. If it leaves out something they show, or "
                "says something they contradict, rewrite it with learn.")
    return f'If your lesson on "{slug}" does not yet say what you found in this study, write it with learn.'


def run_tool(room, hearing, name, raw, zap=None):
    try:
        args = json.loads(raw) if isinstance(raw, str) and raw.strip() else (raw or {})
    except ValueError as e:
        return f"The arguments were not valid JSON ({e})."
    if not isinstance(args, dict):
        return "The arguments must be a JSON object."
    if name == "play":
        return do_play(room, hearing, args, zap)
    if name == "manual":
        topic = str(args.get("topic", ""))
        room.log("manual", topic=topic)
        return etude.manual(topic)
    if name == "note":
        text = str(args.get("text", "")).strip()
        if not text:
            return "The note was empty; nothing was written."
        with open(room.notebook, "a") as f:
            f.write(f"\n- [session {room.s['sessions']}, take {room.s['take']:04d}] {text}\n")
        room.log("note", text=text)
        return f"Written to the notebook ({len(room.notebook.read_text())} characters in all)."
    if name == "learn":
        return room.learn(args.get("topic"), args.get("text"))
    if name == "recall":
        topic = room.topic(args.get("topic"))
        room.log("recall", topic=topic)
        if topic == "notebook":
            return room.notes(3000) or "(the scratch log is empty)"
        if topic:
            return room.page(only=topic) or f"You have no lesson on {topic} yet."
        return room.page() or "(the lessons page is empty)"
    if name == "notebook":
        return room.notes(3000) or "(the scratch log is empty)"
    return f"There is no tool called {name}."


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--room", default=str(HERE / "room"))
    ap.add_argument("--minutes", type=float, default=30)
    ap.add_argument("--target", default="med", choices=["low", "med", "high"])
    ap.add_argument("--effort", default="low")
    ap.add_argument("--fresh", action="store_true", help="start a new conversation (the notebook carries over)")
    ap.add_argument("--sides", action="store_true", help="also report what the ears make of the sides alone (unreliable so far)")
    ap.add_argument("--studies", default="", help="comma-separated machines to study first, in order (e.g. fm4,smpl)")
    a = ap.parse_args()
    FORCED[:] = [m for m in a.studies.split(",") if m]
    room = Room(a.room)
    room.sides = a.sides
    system = SYSTEM.replace("{SIDES}", SIDES_ON if a.sides else "")
    (room.dir / "STOP").unlink(missing_ok=True)
    stop = {"now": False}
    signal.signal(signal.SIGTERM, lambda *_: stop.update(now=True))
    signal.signal(signal.SIGINT, lambda *_: stop.update(now=True))
    log = open(room.dir / "worker.log", "a")
    hearing = zap = None
    try:
        hearing = Hearing(log)
        zap = Zap(room, log)
        s = room.s
        s["sessions"] += 1
        prompt = hashlib.sha256(system.encode()).hexdigest()[:12]
        if s["response_id"] is not None and s.get("prompt") != prompt and not a.fresh:
            print("[room] the instructions changed: starting a new conversation (the notebook carries over)", flush=True)
        rolled = s.pop("roll", None)                             # the last session closed its conversation on purpose
        if rolled and not a.fresh:
            print(f"[room] starting a new conversation from the notebook ({rolled})", flush=True)
        new = a.fresh or bool(rolled) or s["response_id"] is None or s.get("prompt") != prompt
        s["prompt"] = prompt
        if new:
            s.update(chat="practice-" + uuid4().hex, response_id=None, pending=[], repeat=None)
            drop_old_conversations(room)                         # the worker has opened none of them yet
        zap.chat = s["chat"]
        room.save()
        deadline = time.monotonic() + a.minutes * 60
        started, plays0 = time.time(), s["take"]

        def send(items, first=False):
            body = {"model": MODEL, "input": items, "max_output_tokens": 2000, "temperature": 0.6}
            if first:
                body.update(instructions=f"target length: {a.target}\n{system}", tools=TOOLS, reasoning={"effort": a.effort})
            else:
                body["previous_response_id"] = s["response_id"]
            r = zap.call("responses", body)
            calls = [o for o in r.get("output", []) if o.get("type") == "function_call"]
            s.update(response_id=r["id"], pending=[{"call_id": c["call_id"], "name": c["name"], "arguments": c["arguments"]} for c in calls])
            room.save()
            said = " ".join(c.get("text", "") for o in r.get("output", []) if o.get("type") == "message" for c in o.get("content", [])).strip()
            thought = " ".join(x.get("text", "") for o in r.get("output", []) if o.get("type") == "reasoning" for x in o.get("summary", [])).strip()
            if said or thought:
                room.log("say", text=said, reasoning=thought[:4000], status=r.get("status"))
                if said:
                    print(f"[inkling] {said[:300]}", flush=True)
            return r

        def answers():
            out = []
            for c in s["pending"]:
                t0 = time.time()
                text = run_tool(room, hearing, c["name"], c["arguments"], zap)
                print(f"[{c['name']}] {text.replace(SOUND, ' <sound>')[:200]!r} ({time.time() - t0:.1f} s)", flush=True)
                out.append({"type": "function_call_output", "call_id": c["call_id"], "output": text})
            return out

        mins = f"about {a.minutes:.0f} minutes"
        brief = new_study(room) if new or FORCED or not s.get("study") else study_text(room, s["study"])
        study_end = time.monotonic() + STUDY_MIN * 60
        if new:
            page, nb = room.page(), room.notes(5000)
            if page:
                head = f"Your lessons page:\n{page}\n\n"
            elif nb.strip():
                top = ", ".join(m for m, _ in room.played().most_common(7))
                head = ("Your lessons page is empty. These are the latest entries of your old notebook:\n" + nb +
                        "\n\nFirst turn what you already know into lessons with learn: one for each machine you have "
                        f'played a lot ({top}) and one on "stereo". Then begin the study.\n\n')
            else:
                head = 'Your lessons page is empty: this is your first time at the instrument. Read manual("etude") first.\n\n'
            send([{"role": "user", "content": f"Session {s['sessions']} begins; you have {mins}.\n\n{head}{brief}"}], first=True)
        elif s["pending"]:
            send(answers() + [{"role": "user", "content": f"Session {s['sessions']} begins; you have {mins}. "
                                                          f"Carry on with this study.\n\n{brief}"}])
        else:
            send([{"role": "user", "content": f"Session {s['sessions']} begins; you have {mins}. Your context is as you "
                                              f"left it. Carry on with this study.\n\n{brief}"}])
        closing, idle, rounds, rolling = 0, 0, 0, False
        zaps_seen = zap.call("zap/session").get("model_zap_commits") or 0
        while True:
            rounds += 1
            if rounds % 8 == 0:
                z = zap.call("zap/session")
                room.log("memory", active_tokens=z.get("active_tokens"), zaps=z.get("model_zap_commits"),
                         target=z.get("memory_target_tokens"))
                print(f"[memory] {z.get('active_tokens')} tokens active, {z.get('model_zap_commits')} zaps by the model", flush=True)
                if (z.get("active_tokens") or 0) > MAX_ACTIVE and not s.get("roll"):
                    s["roll"] = f"{z['active_tokens']} tokens were active, over the limit of {MAX_ACTIVE}"
            if (s.get("repeat") or {}).get("n", 0) >= STUCK and not s.get("roll"):
                s["roll"] = f"the player asked for the same etude {s['repeat']['n']} times running"
            if s.get("roll") and not closing and not rolling:
                rolling = True
                room.log("roll", why=s["roll"])
                print(f"[room] {s['roll']}: closing this conversation; the next session starts a new one", flush=True)
            late = (stop["now"] or time.monotonic() > deadline or (room.dir / "STOP").exists() or rolling
                    or (room.dir / "STOP_ALL").exists())         # STOP_ALL also ends a long run (long_session.sh)
            if not late and shutil.disk_usage(room.dir).free < 15e9:
                print("[room] under 15 GB of disk left; closing the session", flush=True)
                late = True
            if closing:
                closing += 1
                if not s["pending"] or closing > 5:              # unanswered calls stay pending for the next run
                    break
                items = answers()
            else:
                items = answers()
                if late:
                    closing = 1
                    items.append({"role": "user", "content": (
                        "This conversation is being closed; the next one starts from your lessons page. " if rolling else
                        "Time is nearly up. ") + lesson_ask(room, s["study"]) + " Then say you are done."})
                elif time.monotonic() > study_end:
                    items.append({"role": "user", "content": "That study is over. " + lesson_ask(room, s["study"]) +
                                  " Do that first. Then:\n\n" + new_study(room)})
                    study_end, idle = time.monotonic() + STUDY_MIN * 60, 0
                elif not items and (zap.call("zap/session").get("model_zap_commits") or 0) > zaps_seen:
                    # The turn ended on a zap, which the worker handles and the room never sees: not silence.
                    zaps_seen = zap.call("zap/session").get("model_zap_commits") or 0
                    items.append({"role": "user", "content": "Your turn ended right after your zap, so nothing else "
                                  "was sent: no take was played or interrupted. Carry on: make your next call now."})
                elif not items:
                    idle += 1
                    st = s.get("study") or {}
                    if idle > 4:                                 # still silent after a new study: close, lesson first
                        print("[room] the player stopped playing; closing", flush=True)
                        closing = 1
                        items.append({"role": "user", "content": "The session is closing. " + (
                            lesson_ask(room, st) + " " if st else "") + "Then say you are done."})
                    elif st and idle == 2:                       # silent twice running: take it at its word, move on
                        print(f'[room] the player is done with "{st["machine"]}"; next study', flush=True)
                        room.log("study_done", machine=st["machine"], n=st["n"],
                                 minutes_left=round((study_end - time.monotonic()) / 60, 1))
                        items.append({"role": "user", "content": "You have said you are done with this study, so it "
                                      "ends here. " + lesson_ask(room, st) + " Do that first. Then:\n\n" + new_study(room)})
                        study_end = time.monotonic() + STUDY_MIN * 60
                    elif st and st.get("play"):
                        left = max(1, round((study_end - time.monotonic()) / 60))
                        items.append({"role": "user", "content": (
                            f'Study {st["n"]}, playing "{st["machine"]}", is not over: about {left} minute'
                            f'{"s" if left > 1 else ""} left. Keep playing it as a voice: two {st["machine"]} lanes '
                            "answering each other, pitch moving across a phrase, an exchange you have not tried yet. "
                            f'Add to your lesson on "{play_topic(st)}" with learn if you find something.')})
                    elif st:
                        left = max(1, round((study_end - time.monotonic()) / 60))
                        todo = untried(room, st)
                        items.append({"role": "user", "content": (
                            f'Study {st["n"]} on "{st["machine"]}" is not over: about {left} minute{"s" if left > 1 else ""} '
                            f'left. Keep "{st["machine"]}" in every take until then. '
                            + (f"Knobs you have not yet moved on it alone: {', '.join(todo)}. Try them one at a time, "
                               "low against high. " if todo else
                               "You have moved every knob once; now check what surprised you, one knob at a time. ")
                            + "Rewrite your lesson with learn if you find something new.")})
                    else:
                        items.append({"role": "user", "content": "Carry on practising: play something."})
                else:
                    idle = 0
                    zaps_seen = zap.call("zap/session").get("model_zap_commits") or 0
            send(items)
        z = zap.call("zap/session")
        room.log("end", minutes=round((time.time() - started) / 60, 1), plays=s["take"] - plays0, rounds=rounds,
                 active_tokens=z.get("active_tokens"), zaps=z.get("model_zap_commits"), pending=len(s["pending"]))
        print(f"[room] session {s['sessions']} over: {s['take'] - plays0} takes in {(time.time() - started) / 60:.1f} min, "
              f"{z.get('active_tokens')} tokens active, {z.get('model_zap_commits')} zaps by the model", flush=True)
    finally:
        room.save()
        if zap:
            zap.close()
            shutil.rmtree(zap.run, ignore_errors=True)
        if hearing:
            hearing.close()
        (room.dir / "STOP").unlink(missing_ok=True)


if __name__ == "__main__":
    main()
