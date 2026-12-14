#!/usr/bin/env python3
"""A short way to play Leviathan: an etude (small JSON) -> a full project -> a WAV.

    etude.py render ETUDE.json OUT_DIR      builds OUT_DIR/project.leviathan.json, validates it, renders OUT_DIR/take.wav
    etude.py manual [TOPIC]                 the player's manual (the etude format, machines, catalog sections, docs)

The etude format is described in MANUAL_ETUDE below; that text is what the player reads.
"""
import json, os, re, subprocess, sys
from functools import lru_cache
from pathlib import Path

HOME = Path.home()
CLONE = Path(os.environ.get("LEVIATHAN_RENDER", str(HOME / "leviathan-render")))  # a Leviathan clone, built --release
LEV = CLONE / "target/release/leviathan-app"
# The 16-sample pack is not published: a project whose extended_sampler holds the samples, and one JSON line per sample.
PACK_PROJECT = Path(os.environ.get("INKLING_PACK_PROJECT", str(HOME / "inkling-pack/pack.leviathan.json")))
PACK_INFO = Path(os.environ.get("INKLING_PACK_INFO", str(HOME / "inkling-pack/samples.jsonl")))
ROWS, LANES, MAX_SECONDS = 64, 8, 60.0
RATES = {"Quarter": 0.25, "Half": 0.5, "OneX": 1.0, "TwoX": 2.0, "FourX": 4.0, "EightX": 8.0}
AUTO = {"z": 0.2, "roll": 0.0, "feedback": 0.4, "byte_word": 60, "byte_override": False}

MANUAL_ETUDE = """THE ETUDE FORMAT (the argument of play)

{"bpm": 120,            40-240
 "rows": 16,            1-64 rows are played; one row is a 16th note at rate "OneX"
 "loops": 2,            how many times the rows repeat (1-8); the whole take is capped at 60 s
 "tail": 1.5,           seconds of ring-out after the last row (0-8)
 "rate": "OneX",        Quarter, Half, OneX, TwoX, FourX, EightX
 "swing": 0.5,          0.5-0.75
 "lanes": [             up to 8 lanes, played together
   {"machine": "fm4",                     a machine slug: see manual("machines")
    "params": {"1": 0.6, "Cutoff": 0.4},  the lane's 8 sound parameters (coda: 17), by index 0-7 or by label; the rest stay at
                                          the machine's defaults. A list of 8 numbers also works. All are 0-1.
    "level": 0.7, "pan": 0.0,             level 0-1.25 (keep the sum over lanes under 4.5), pan -1 (left) .. +1 (right)
    "delay_send": 0.0, "fx_send": 0.0,    0-1. Pan and the sends are what make a take stereo: see manual("stereo")
    "insert": {"kind": "chorus"},         a stereo effect on the lane: chorus, phaser, ring_mod; see manual("fx")
    "notes": [[0, 48], [4, 51, 110, 0.8],              [row, midi, velocity (1-127, default 100), gate (0-1, default 0.5)]
              {"row": 8, "midi": 55, "vel": 90, "gate": 0.5,
               "lock": {"2": 0.9},       per-note parameter locks: this note only, parameter index -> value
               "retrig": 1, "micro": 0, "prob": 100, "machine": "sub"}]}],   "machine" plays this one note on another machine
 "automation": {"z": 0.2, "roll": 0.0, "feedback": 0.4},   the pattern's performance row (one object for all rows, or a list per row)
 "pack": false,         true loads the 16-sample pack into the extended sampler: see manual("pack")
 "sampler_window": "off",   off, trim, slices4, slices8, slices16
 "song": {...},         sections played in a chain, in place of the lanes' notes: see manual("song")
 "patch": {...},        Patch Studio: modules and cables that play with the take: see manual("patch")
 "extra": {}}           any other top-level project fields, merged as they are (master_send, delay_mode, bender_params,
                        lane_dynamics, mastering, instruments.echo ...): see manual("writing") and manual("quirks")

On a "smpl" lane with "pack": true, a note may say {"row": 0, "bank": 7} to play sample bank 7 at its own pitch (midi 60),
and {"row": 0, "bank": 7, "slice": 2} to play slice 2 when sampler_window is slices4/8/16.

What comes back: what your ears heard, then measurements of the take: length, peak and RMS level, how the
energy divides between sub (<60 Hz), low (60-250), low-mid (250-2k), high (2k-8k) and air (>8k), the centroid, the
crest factor, onsets per second, a Stereo line (width, left/right correlation, which side it leans to), the level
and placement of each lane, and any warnings from the instrument."""


MANUAL_STEREO = """STEREO ON LEVIATHAN (measured on this instrument)

Every machine makes a mono voice, and every voice starts in the centre. With all lanes at pan 0 and no sends, left and
right are identical and the take is mono. (The one exception found: esq1 has a trace of its own stereo, about -37 dB.)

What creates stereo:
- "pan" on a lane, -1 (left) to +1 (right), places that voice. One lane at pan 0.5 leans right by 8 dB. Two lanes at
  -0.4 and +0.4 give a width of about -9 dB.
- "delay_send" on a lane, 0-1, feeds the stereo delay: at 0.4 the width is about -17 dB.
  "extra": {"delay_mode": "slapback"} or {"delay_mode": "long_ping_pong"} chooses the delay.
- "fx_send" on a lane, 0-1, feeds the effects return: at 0.4 the width is about -26 dB.
- "extra": {"master_send": 0.3} sends the whole mix to the effects: about -20 dB.

What does not create stereo: the Spread, TwinSpread and Detune parameters (ens, chrd, otis2, fm4), the lane inserts
(chorus, phaser, ring_mod), and lane_dynamics width on a centred lane. They change the tone; the take stays mono.

The taste to play to (the owner's):
- The low end has a bit more mono presence than the top. Lows stay near the centre; the highs carry the width.
  In the Stereo line, the low band should read narrower (a more negative number) than the high band.
- No hard panning. Keep pans within about -0.4 to +0.4.

Reading the Stereo line of a take:
- width: the level of the sides against the centre. Mono is "none". The finished tracks so far measured -19 to -16 dB.
- by band: the same measure for low (under 250 Hz), mid (250 Hz - 2 kHz) and high (over 2 kHz). "centre only" means that
  band has nothing in the sides.
- left/right correlation: +1 means both sides move together, near 0 means they are unrelated, below 0 they cancel in mono.
- leans: which side is louder, and by how much. A balanced mix leans by less than 1 dB.

A layout that works: kick, sub and bass at pan 0 with no sends; mid voices at about -0.2 to +0.2; high voices at about
-0.35 to +0.35; delay_send or fx_send on the mid and high voices for depth. Put different voices on the two sides:
the same voice at mirrored pans cancels out of the sides.

Your ears take in left and right together (the mid), so they do not tell you where a voice sits: the Stereo line and
the lane placements do."""


@lru_cache(None)
def catalog(section):
    out = subprocess.run([str(LEV), "--catalog", "--compact", "--section", section], capture_output=True, text=True, check=True)
    return json.loads(out.stdout)


PATCH_CATALOG = Path(__file__).resolve().parent / "patch-catalog.json"   # for builds without --catalog --section patch


@lru_cache(None)
def patch_catalog():
    """Every Patch Studio module (its saved JSON as the palette adds it, and its ports), the cable endpoints, the lane
    return modes and the graph limits."""
    try:
        return catalog("patch")["patch"]
    except (subprocess.CalledProcessError, KeyError, ValueError):
        return json.loads(PATCH_CATALOG.read_text())["patch"]


def patch_types():
    out = {}
    for m in patch_catalog()["modules"]:
        out.setdefault(m["type"], m)
    return out


# Coda Vowel is a Patch Studio module, not a lane machine. A "coda" lane plays it: the lane's notes drive the module
# (pitch, strike, velocity) and its sound replaces the lane's own voice. Each knob is 0-1 over the module's range.
CODA_KNOBS = [  # label, field, low, high, module default
    ("Stretch", "time_stretch", 1.0, 16.0, 8.0),
    ("SacLen", "sac_length_cm", 2.0, 5.0, 2.19),
    ("Diphthong", "diphthong_cm", -1.5, 1.5, 0.66),
    ("Vowel", "vowel_morph", 0.0, 1.0, 0.0),
    ("IPI", "ipi_ms", 1.5, 6.0, 3.104),
    ("Echo", "echo_decay", 0.0, 0.88, 0.45),
    ("CodaDur", "coda_duration_s", 0.08, 4.0, 1.15),
    ("Rhythm", "rhythm", 0.0, 1.0, 0.375),
    ("OffAxis", "off_axis", 0.0, 1.0, 0.22),
    ("Shunt", "valve_shunt", 0.0, 1.0, 1.0),
    ("Profile", "profile", 0.0, 1.0, 1 / 12),
    ("Coartic", "coarticulation", 0.0, 1.0, 0.35),
    ("PulseGate", "first_pulse_gate", 0.0, 1.0, 0.0),
    ("FormantQ", "formant_q", 3.0, 16.0, 6.5),
    ("InGain", "input_gain", 0.0, 2.0, 1.0),
    ("Spread", "stereo_spread", 0.0, 1.0, 0.35),
    ("Strike", "strike_level", 0.0, 1.0, 0.85),
]
CODA_RHYTHMS = ["single_click", "coda113", "regular5_r", "increasing9i"]
CODA_PROFILES = ["ec1_corpus", "atwood", "fork", "pinchy", "tbb", "jocasta"]
CODA_CHOICES = {"rhythm": CODA_RHYTHMS, "profile": CODA_PROFILES}
CODA_CARRIER = "sub"
CODA_MAKEUP_DB = 15.0   # the module comes back through the lane about 13 dB under its own output; v2 is 3 dB quieter
CODA_ABOUT = (
    "Coda Vowel: a sperm whale's click and vowel, slowed down. Each note strikes the phonic lips; the click rings "
    "through the spermaceti organ (a comb of echoes IPI apart) and the distal air sac (a vowel filter). Pitch moves the "
    "formants: midi 60 plays them as set, an octave up doubles them and halves the echo spacing. Knobs, 0-1 over: "
    "Stretch 1-16x slowdown (8x puts the whale's 4-8 kHz formants at 500-1000 Hz); SacLen 2-5 cm (longer is lower); "
    "Diphthong -1.5..+1.5 cm of sac change across a phrase (positive falls); Vowel 0 a (air-sac valve shut: one formant and the full bright click) .. 1 i (valve open: two formants, the top "
    "end muffled); "
    "IPI 1.5-6 ms between echoes; Echo 0-0.88 echo feedback; CodaDur 0.08-4 s for a whole phrase; Rhythm picks what one "
    "note fires: under 0.25 one click, 0.25-0.5 a 1+1+3 coda (five clicks), 0.5-0.75 five even clicks, 0.75 and up nine "
    "slowing clicks; OffAxis 0-1 where you listen from: 0 in front of the head, on the beam (brightest), 0.61 above the back "
    "(110 degrees, where tags sit), 1 behind (the top end shaded away); Shunt 0-1 how much the open valve does: 1 the full "
    "muffle and echo change of i, 0 none (Vowel then moves only the formants, and the click stays bright); "
    "Profile picks whose i, from the recorded whales (a is set by SacLen alone, so Profile does nothing at Vowel 0): "
    "under 0.17 EC1 Corpus (the average of many), then Atwood, Fork (its i is an even pair of peaks), Pinchy, TBB, and "
    "0.83 and up Jocasta (the highest voice, its upper i peak the strongest); Coartic 0-1 how slowly the sac follows its "
    "own glide (Diphthong) and returns between notes: 0 at once, 1 smooth (about 0.2 s); "
    "PulseGate 0-1 takes the echoes away (1 leaves only the first pulse); FormantQ 3-16 how sharp the formants ring "
    "(higher is narrower and more pitched); InGain 0-2 how loud the excite lane enters the sac; Spread 0-1 how wide the "
    "echoes spread in stereo; Strike 0-1 how hard the lips strike. Coda has 17 knobs, 0-16. A coda lane can also take "
    "\"excite\": the index of another, non-coda lane in the take; that lane's sound is fed into the whale's head too, at "
    "InGain, and still plays on its own lane; set that lane's level to 0 to hear it only through the whale. Per-note locks do not reach it. At most two coda lanes in a take.")


def _coda_machine():
    return {"slug": "coda", "name": "Coda Vowel", "badge": "CODA", "id": None,
            "params": [{"idx": i, "label": k[0], "default": round((k[4] - k[2]) / (k[3] - k[2]), 4)}
                       for i, k in enumerate(CODA_KNOBS)],
            "about": CODA_ABOUT}


def _coda_params(vals):
    out = {}
    for (label, field, lo, hi, _), v in zip(CODA_KNOBS, vals):
        ch = CODA_CHOICES.get(field)
        out[field] = ch[min(len(ch) - 1, int(v * len(ch)))] if ch else round(lo + v * (hi - lo), 4)
    return out


def _coda_patch(lanes):
    """lane index -> (knob values, excite lane or None); returns instruments.patch_studio: per coda lane, Coda Vowel ->
    VCA -> the lane, with the excite lane's audio into the module's Excite L/R."""
    nodes, cables, modes = [], [], ["auto"] * LANES
    for k, (lane, (vals, excite)) in enumerate(sorted(lanes.items())):
        cv, vca = 2 * k + 1, 2 * k + 2
        nodes.append({"id": cv, "pos": [280.0, 150.0 + 200.0 * k], "bypassed": False, "run_mode": "composition",
                      "module": {"type": "coda_vowel", "params": _coda_params(vals)}})
        nodes.append({"id": vca, "pos": [520.0, 150.0 + 200.0 * k], "bypassed": False, "run_mode": "composition",
                      "module": {"type": "vca", "gain_db": CODA_MAKEUP_DB, "exponential": False}})
        for kind, port in (("lane_pitch", 0), ("lane_gate", 1), ("lane_vel", 3)):
            cables.append({"source": {"kind": kind, "lane": lane}, "dest": {"kind": "node_in", "node_id": cv, "port": port}})
        if excite is not None:
            cables.append({"source": {"kind": "lane_audio", "lane": excite}, "dest": {"kind": "node_in", "node_id": cv, "port": 2}})
        cables.append({"source": {"kind": "node_out", "node_id": cv, "port": 0}, "dest": {"kind": "node_in", "node_id": vca, "port": 0}})
        cables.append({"source": {"kind": "node_out", "node_id": vca, "port": 0}, "dest": {"kind": "lane_audio_return", "lane": lane}})
        modes[lane] = "replace"
    return {"version": 1, "enabled": True, "aux_gain": 0.8, "lane_return_modes": modes, "layout": "off",
            "next_node_id": len(nodes) + 1, "nodes": nodes, "cables": cables}


def machines():
    return {**{m["slug"]: m for m in catalog("machines")["machines"]}, "coda": _coda_machine()}


class Bad(ValueError):
    pass


def _num(v, lo, hi, name):
    try:
        f = float(v)
    except (TypeError, ValueError):
        raise Bad(f"{name} must be a number, got {v!r}")
    if not lo <= f <= hi:
        raise Bad(f"{name} must be between {lo} and {hi}, got {f}")
    return f


def _params(m, given):
    vals = [p["default"] for p in m["params"]]
    n = len(vals)
    if given is None:
        return vals
    if isinstance(given, list):                       # 8 numbers also work for coda (ten knobs): the rest stay at defaults
        if not 8 <= len(given) <= n:
            raise Bad(f"params as a list needs {n} numbers, got {len(given)}")
        return [_num(v, 0, 1, "a parameter") for v in given] + vals[len(given):]
    squash = lambda x: re.sub(r"[^a-z0-9]", "", str(x).lower())
    labels = {squash(p["label"]): p["idx"] for p in m["params"]}
    for k, v in given.items():
        pk = re.fullmatch(r"p(\d+)", squash(k))
        idx = int(k) if str(k).isdigit() else int(pk.group(1)) if pk else labels.get(squash(k))
        if idx is None and len(squash(k)) >= 3:                  # a short form such as "Reso", when only one label fits
            fits = [i for lab, i in labels.items() if lab.startswith(squash(k))]
            idx = fits[0] if len(fits) == 1 else None
        if idx is None or not 0 <= idx < n:
            raise Bad(f"{m['slug']} has no parameter {k!r}; its parameters are " +
                      ", ".join(f"{p['idx']} {p['label']}" for p in m["params"]))
        vals[idx] = _num(v, 0, 1, f"parameter {k}")
    return vals


def _cell(n, ms, window):
    if isinstance(n, list):
        if not 2 <= len(n) <= 4:
            raise Bad(f"a note list is [row, midi, velocity, gate], got {n}")
        n = dict(zip(("row", "midi", "vel", "gate"), n))
    if not isinstance(n, dict) or "row" not in n:
        raise Bad(f"a note needs a row, got {n!r}")
    row = int(_num(n["row"], 0, ROWS - 1, "row"))
    lock, machine = dict(n.get("lock") or {}), -1
    if "machine" in n:
        if n["machine"] not in ms or n["machine"] == "coda":
            raise Bad(f"unknown machine {n['machine']!r}" + ("; coda plays only on its own lane" if n["machine"] == "coda" else ""))
        machine = ms[n["machine"]]["id"]
    if "bank" in n:
        lock["3"] = (int(_num(n["bank"], 0, 15, "bank")) + 0.5) / 16
        if "slice" in n:
            count = {"slices4": 4, "slices8": 8, "slices16": 16}.get(window)
            if not count:
                raise Bad("a slice needs sampler_window slices4, slices8 or slices16")
            lock["4"] = (int(_num(n["slice"], 0, count - 1, "slice")) + 0.5) / count
    vel = n.get("vel", n.get("velocity", 100))
    if isinstance(vel, float) and 0 < vel <= 1:                  # a 0-1 velocity
        vel = max(1, round(vel * 127))
    mask, vals = 0, [0.0] * 8
    for k, v in lock.items():
        i = int(_num(k, 0, 7, "a lock index"))
        mask |= 1 << i
        vals[i] = round(_num(v, 0, 1, "a lock value"), 4)
    return row, {
        "active": True, "air": bool(n.get("air", False)), "midi": int(_num(n.get("midi", 60), 0, 127, "midi")),
        "velocity": int(_num(vel, 1, 127, "velocity")),
        "gate_fraction": min(_num(n.get("gate", 0.5), 0.01, 64, "gate"), 1.0), "probability": int(_num(n.get("prob", 100), 0, 100, "prob")),
        "fill": n.get("fill", "Always"), "lock": {"machine": machine, "mask": mask, "values": vals},
        "micro_offset": int(_num(n.get("micro", 0), -127, 127, "micro")), "retrig": int(_num(n.get("retrig", 1), 1, 8, "retrig")),
    }


def _empty():
    return {"active": False, "air": False, "midi": 60, "velocity": 100, "gate_fraction": 0.5, "probability": 100,
            "fill": "Always", "lock": {"machine": -1, "mask": 0, "values": [0.0] * 8}, "micro_offset": 0, "retrig": 1}


def _pattern(sec, k, ms, window, coda, n_lanes, in_song):
    """One section (rows, rate, swing, automation, notes by lane) -> a project pattern."""
    where = f"section {k}: " if in_song else ""
    rows = sec["rows"]
    lanes = [[_empty() for _ in range(ROWS)] for _ in range(LANES)]
    for key, notes in sec["notes"].items():
        i = int(key) if str(key).isdigit() else -1
        if not 0 <= i < n_lanes or i not in sec.get("_valid", range(n_lanes)):
            raise Bad(f"{where}notes for lane {key!r}, but the lanes are 0-{n_lanes - 1}")
        if not isinstance(notes, list):
            raise Bad(f"{where}lane {i}: notes are a list")
        for n in notes:
            if i in coda and isinstance(n, dict) and ({"lock", "bank", "machine"} & set(n)):
                raise Bad(f"lane {i}: a coda lane takes no per-note lock, bank or machine; set its knobs in the lane's params")
            row, cell = _cell(n, ms, window)
            if row >= rows:
                raise Bad(f"{where}lane {i}: a note on row {row}, but only rows 0-{rows - 1} are played")
            lanes[i][row] = cell
    auto = sec.get("automation") or {}
    if isinstance(auto, dict):
        auto = [auto] * ROWS
    if not isinstance(auto, list) or not all(isinstance(a, dict) and set(a) <= set(AUTO) for a in auto):
        raise Bad(f"{where}automation is an object (or a list of objects) with any of {list(AUTO)}")
    auto = [{**AUTO, **(auto[r] if r < len(auto) else auto[-1] if auto else {})} for r in range(ROWS)]
    out = {"length": rows, "rate": sec["rate"], "lanes": lanes, "automation": auto}
    if "swing" in sec:
        out["swing"] = _num(sec["swing"], 0.5, 0.75, f"{where}swing")
    return out


def _song(song, rows, rate):
    """{"sections": [...], "chain": [...]} -> (sections with defaults filled in, chain)."""
    if not isinstance(song, dict) or set(song) - {"sections", "chain"} or not isinstance(song.get("sections"), list):
        raise Bad('"song" is {"sections": [section, ...], "chain": [section index, ...]}')
    secs = song["sections"]
    if not 1 <= len(secs) <= 16:
        raise Bad("a song has 1-16 sections")
    out = []
    for k, sec in enumerate(secs):
        if not isinstance(sec, dict) or set(sec) - {"rows", "bars", "rate", "swing", "automation", "notes"}:
            raise Bad(f"section {k} is an object with any of rows (or bars), rate, swing, automation, notes")
        r = sec.get("rows", min(ROWS, int(_num(sec["bars"], 0.0625, 4, "bars") * 16)) if "bars" in sec else rows)
        rt = sec.get("rate", rate)
        if rt not in RATES:
            raise Bad(f"section {k}: rate must be one of {list(RATES)}")
        notes = sec.get("notes") or {}
        if not isinstance(notes, dict):
            raise Bad(f'section {k}: notes are {{"lane index": [notes], ...}}')
        out.append({**sec, "rows": int(_num(r, 1, ROWS, f"section {k} rows")), "rate": rt, "notes": notes})
    chain = song.get("chain", list(range(len(secs))))
    if not isinstance(chain, list) or not 1 <= len(chain) <= 64 or not all(
            isinstance(c, int) and not isinstance(c, bool) and 0 <= c < len(secs) for c in chain):
        raise Bad(f"chain is a list of 1-64 section indexes, 0-{len(secs) - 1}")
    return out, chain


INSERT_KINDS = ("off", "chorus", "phaser", "ring_mod")


def _insert(ins, i):
    if not isinstance(ins, dict) or ins.get("kind") not in INSERT_KINDS or set(ins) - {"kind", "mix", "rate", "depth", "tone"}:
        raise Bad(f'lane {i}: insert is {{"kind": one of {list(INSERT_KINDS)}, "mix", "rate", "depth", "tone" (0-1)}}')
    out = {"kind": ins["kind"], "mix": 0.5, "rate": 0.3, "depth": 0.5, "tone": 0.5}
    for k in ("mix", "rate", "depth", "tone"):
        if k in ins:
            out[k] = _num(ins[k], 0, 1, f"insert {k}")
    return out


def _patch(patch, coda):
    """The player's own Patch Studio graph, with the coda lanes' nodes added after it."""
    pc = patch_catalog()
    types = patch_types()
    patch = {} if patch is None else patch
    if not isinstance(patch, dict) or set(patch) - {"nodes", "cables", "lane_return_modes", "aux_gain"}:
        raise Bad('"patch" is {"nodes": [...], "cables": [...], "lane_return_modes": {...}, "aux_gain": 0.8}: see manual("patch")')
    nodes, ids = [], set()
    for k, n in enumerate(patch.get("nodes") or []):
        if not isinstance(n, dict) or set(n) - {"id", "module", "bypassed", "run_mode"} or not isinstance(n.get("module"), dict):
            raise Bad(f'patch node {k} is {{"id": 1, "module": {{"type": ..., ...}}}} (optional "bypassed", "run_mode")')
        nid = n.get("id")
        if not isinstance(nid, int) or isinstance(nid, bool) or not 1 <= nid <= 999 or nid in ids:
            raise Bad(f"patch node {k}: id is a whole number 1-999, different for each node")
        if n["module"].get("type") not in types:
            raise Bad(f"patch node {nid}: no module type {n['module'].get('type')!r}; see manual(\"patch\")")
        if n.get("run_mode", "composition") not in ("composition", "free"):
            raise Bad(f"patch node {nid}: run_mode is composition or free")
        ids.add(nid)
        module = json.loads(json.dumps(types[n["module"]["type"]]["module"]))   # settings left out keep the palette's
        _merge(module, n["module"])
        nodes.append({"id": nid, "pos": [100.0 + 230.0 * (k % 4), 100.0 + 190.0 * (k // 4)],
                      "bypassed": bool(n.get("bypassed", False)), "run_mode": n.get("run_mode", "composition"),
                      "module": module})
    cables = patch.get("cables") or []
    if not isinstance(cables, list) or not all(isinstance(c, dict) and set(c) == {"source", "dest"} for c in cables):
        raise Bad('patch cables are [{"source": {"kind": ...}, "dest": {"kind": ...}}, ...]: see manual("patch")')
    fixed_src = {x["source"]["kind"]: x["kind"] for x in pc["sources"] if x["source"]["kind"] != "node_out"}
    fixed_dst = {x["dest"]["kind"]: x["kind"] for x in pc["dests"] if x["dest"]["kind"] != "node_in"}
    by_id = {n["id"]: types[n["module"]["type"]] for n in nodes}

    def end_kind(e, side, k):
        what = "source" if side == "outputs" else "dest"
        if not isinstance(e, dict) or "kind" not in e:
            raise Bad(f"cable {k}: its {what} is an object with a \"kind\"")
        kind, fixed = e["kind"], fixed_src if side == "outputs" else fixed_dst
        if kind in ("node_out", "node_in"):
            m = by_id.get(e.get("node_id"))
            ports = m[side] if m else []
            port = e.get("port")
            if m is None or not isinstance(port, int) or not 0 <= port < len(ports):
                raise Bad(f"cable {k}: {what} {json.dumps(e)}: " + (f"node {e.get('node_id')} has {side[:-1]} ports 0-{len(ports) - 1}" if m else f"there is no node {e.get('node_id')!r}"))
            return ports[port]["kind"], f"node {e['node_id']} port {port} {ports[port]['name']}"
        if kind not in fixed:
            raise Bad(f"cable {k}: no {what} kind {kind!r}; the kinds are {sorted(fixed) + [('node_out' if side == 'outputs' else 'node_in')]}")
        if "lane" in kind or kind.startswith("lane_"):
            if not isinstance(e.get("lane"), int) or not 0 <= e["lane"] < LANES:
                raise Bad(f"cable {k}: {what} {kind} needs \"lane\": 0-7")
        return fixed[kind], kind + (f" {e['lane']}" if "lane" in e else "")

    for k, c in enumerate(cables):
        (ka, na), (kb, nb) = end_kind(c["source"], "outputs", k), end_kind(c["dest"], "inputs", k)
        if ka != kb:
            raise Bad(f"cable {k}: {na} ({ka}) into {nb} ({kb}): a cable joins ports of the same kind")
    modes = ["auto"] * LANES
    given = patch.get("lane_return_modes") or {}
    if isinstance(given, list):
        given = dict(enumerate(given))
    if not isinstance(given, dict):
        raise Bad('lane_return_modes is {"lane index": "auto" | "sum" | "replace"}')
    for k, v in given.items():
        i = int(k) if str(k).isdigit() else -1
        if not 0 <= i < LANES or v not in pc["lane_return_modes"]:
            raise Bad(f'lane_return_modes: lane {k!r} -> {v!r}; lanes are 0-7 and modes {pc["lane_return_modes"]}')
        if i in coda and v != "replace":
            raise Bad(f"lane {i} is a coda lane: its return is always replace")
        modes[i] = v
    graph = {"version": 1, "enabled": True, "aux_gain": _num(patch.get("aux_gain", 0.8), 0, 2, "aux_gain"),
             "lane_return_modes": modes, "layout": "off", "nodes": nodes, "cables": list(cables)}
    if coda:
        base = max(ids, default=0)
        cg = _coda_patch(coda)
        remap = {n["id"]: n["id"] + base for n in cg["nodes"]}
        for n in cg["nodes"]:
            graph["nodes"].append({**n, "id": remap[n["id"]], "pos": [n["pos"][0], n["pos"][1] + 800.0]})
        for c in cg["cables"]:
            c = json.loads(json.dumps(c))
            for end in ("source", "dest"):
                if "node_id" in c[end]:
                    c[end]["node_id"] = remap[c[end]["node_id"]]
            graph["cables"].append(c)
        for i, m in enumerate(cg["lane_return_modes"]):
            if m == "replace":
                graph["lane_return_modes"][i] = "replace"
    if len(graph["nodes"]) > pc["max_nodes"]:
        raise Bad(f"a patch holds at most {pc['max_nodes']} nodes, and each coda lane uses 2; this one has {len(graph['nodes'])}")
    if len(graph["cables"]) > pc["max_cables"]:
        raise Bad(f"a patch holds at most {pc['max_cables']} cables, and each coda lane uses 5-6; this one has {len(graph['cables'])}")
    graph["next_node_id"] = max((n["id"] for n in graph["nodes"]), default=0) + 1
    return graph


def _merge(a, b):
    for k, v in b.items():
        if isinstance(v, dict) and isinstance(a.get(k), dict):
            _merge(a[k], v)
        else:
            a[k] = v


def build(spec):
    """etude -> (project dict, render settings). Raises Bad with a message the player can act on."""
    if not isinstance(spec, dict) or not isinstance(spec.get("lanes"), list) or not spec["lanes"]:
        raise Bad('an etude needs "lanes": a list with at least one lane')
    spec = dict(spec)
    if "bars" in spec and "rows" not in spec:                    # a bar is 16 rows
        spec["rows"] = min(ROWS, int(_num(spec.pop("bars"), 0.0625, 4, "bars") * 16))
    spec.pop("bars", None)
    notice = []
    song = spec.get("song")
    if song is not None and any(isinstance(l, dict) and "notes" in l for l in spec["lanes"]):
        raise Bad('with "song", the notes go in the song\'s sections ("notes": {"lane index": [...]}), not in the lanes')
    if song is None and not any(isinstance(l, dict) and l.get("notes") for l in spec["lanes"]):
        spec["lanes"] = [dict(l, notes=[[0, 48]]) if isinstance(l, dict) else l for l in spec["lanes"]]
        notice.append("No notes were given, so each lane played one note (midi 48) on row 0.")
    known = {"bpm", "rows", "loops", "tail", "rate", "swing", "lanes", "automation", "pack", "sampler_window", "extra",
             "song", "patch"}
    if set(spec) - known:
        raise Bad(f"unknown etude fields {sorted(set(spec) - known)}; put other project fields under \"extra\"")
    ms = machines()
    bpm = _num(spec.get("bpm", 120), 40, 240, "bpm")
    rows = int(_num(spec.get("rows", 16), 1, ROWS, "rows"))
    loops = int(_num(spec.get("loops", 2), 1, 8, "loops"))
    tail = _num(spec.get("tail", 1.5), 0, 8, "tail")
    rate = spec.get("rate", "OneX")
    if rate not in RATES:
        raise Bad(f"rate must be one of {list(RATES)}")
    window = spec.get("sampler_window", "off")
    if len(spec["lanes"]) > LANES:
        raise Bad("at most 8 lanes")
    channels, patches, names, coda, notes_of, inserts = [], [], [], {}, {}, {}
    for i in range(LANES):
        ln = spec["lanes"][i] if i < len(spec["lanes"]) else None
        if ln is None:
            channels.append({"level": 0.0, "pan": 0.0, "delay_send": 0.0, "fx_send": 0.0})
            patches.append({"machine": "kick", "params": [p["default"] for p in ms["kick"]["params"]]})
            continue
        if not isinstance(ln, dict) or ln.get("machine") not in ms:
            raise Bad(f"lane {i}: unknown machine {ln.get('machine') if isinstance(ln, dict) else ln!r}; the machines are " + ", ".join(ms))
        extra = set(ln) - {"machine", "params", "level", "pan", "delay_send", "fx_send", "notes", "excite", "insert"}
        if extra:
            raise Bad(f"lane {i}: unknown fields {sorted(extra)}")
        m = ms[ln["machine"]]
        names.append(m["slug"])
        vals = _params(m, ln.get("params"))
        if "excite" in ln and m["slug"] != "coda":
            raise Bad(f"lane {i}: only a coda lane takes excite")
        if m["slug"] == "coda":
            coda[i] = (vals, ln.get("excite"))
            patches.append({"machine": CODA_CARRIER, "params": [p["default"] for p in ms[CODA_CARRIER]["params"]]})
        else:
            patches.append({"machine": m["slug"], "params": vals})
        channels.append({"level": _num(ln.get("level", 0.7), 0, 1.25, "level"), "pan": _num(ln.get("pan", 0), -1, 1, "pan"),
                         "delay_send": _num(ln.get("delay_send", 0), 0, 1, "delay_send"),
                         "fx_send": _num(ln.get("fx_send", 0), 0, 1, "fx_send")})
        notes_of[i] = ln.get("notes") or []
        if ln.get("insert") is not None:
            inserts[i] = _insert(ln["insert"], i)
    if song is None:
        sections = [{"rows": rows, "rate": rate, "notes": notes_of, "automation": spec.get("automation"),
                     **({"swing": spec["swing"]} if "swing" in spec else {})}]
        chain = [0]
    else:
        sections, chain = _song(song, rows, rate)
    patterns = [_pattern(sec, k, ms, window, coda, len(spec["lanes"]), song is not None) for k, sec in enumerate(sections)]
    if not any(c["active"] for p in patterns for l in p["lanes"] for c in l):
        raise Bad("the etude has no notes")
    seconds = sum(patterns[c]["length"] * 0.25 / RATES[patterns[c]["rate"]] * 60 / bpm for c in chain)
    while loops > 1 and seconds * loops + tail > MAX_SECONDS:
        loops -= 1
    if seconds + tail > MAX_SECONDS:
        raise Bad(f"one pass is {seconds:.0f} s; keep a take under {MAX_SECONDS:.0f} s")
    project = {"version": 5, "bpm": bpm, "channels": channels, "lane_patches": patches, "patterns": patterns,
               "selected_pattern": 0, "chain": chain, "sample_banks": [None] * 4, "instruments": {"sampler_window": window}}
    if inserts:
        off = {"kind": "off", "mix": 0.5, "rate": 0.3, "depth": 0.5, "tone": 0.5}
        project["instruments"]["lane_inserts"] = [inserts.get(i, off) for i in range(LANES)]
    if len(coda) > 2:
        raise Bad("at most two coda lanes in a take")
    for i, (_, ex) in coda.items():
        if ex is not None and (not isinstance(ex, int) or isinstance(ex, bool) or not 0 <= ex < len(spec["lanes"])
                               or ex == i or ex in coda or spec["lanes"][ex] is None):
            raise Bad(f"lane {i}: excite is the index of another lane in the take that is not a coda lane, got {ex!r}")
    if coda or spec.get("patch") is not None:
        project["instruments"]["patch_studio"] = _patch(spec.get("patch"), coda)
    if spec.get("pack"):
        project["instruments"]["extended_sampler"] = json.loads(PACK_PROJECT.read_text())["instruments"]["extended_sampler"]
    if spec.get("extra"):
        if not isinstance(spec["extra"], dict) or set(spec["extra"]) & {"patterns", "chain", "selected_pattern", "version"}:
            raise Bad('"extra" is an object of project fields other than patterns, chain, selected_pattern and version')
        _merge(project, spec["extra"])
    return project, {"loops": loops, "tail": tail, "seconds": round(seconds * loops, 2), "lanes": names, "notice": notice,
                     "chain": song is not None}


def render(spec, out):
    """Returns {ok, error|wav, seconds, tail, lanes, warnings, lane_levels}."""
    out = Path(out); out.mkdir(parents=True, exist_ok=True)
    try:
        project, how = build(spec)
    except Bad as e:
        return {"ok": False, "error": str(e)}
    pj = out / "project.leviathan.json"
    pj.write_text(json.dumps(project))
    v = subprocess.run([str(LEV), "--validate", str(pj)], capture_output=True, text=True)
    lines = [l.strip() for l in (v.stdout + v.stderr).splitlines() if l.strip()]
    if v.returncode != 0:
        return {"ok": False, "error": "the instrument refused the project: " + " | ".join(lines)[:900]}
    hidden = [f"lanes[{i}]" for i, n in enumerate(how["lanes"]) if n == "coda"]   # the coda's carrier lane: not the player's
    feeds = [f"lanes[{l['excite']}]" for l in spec["lanes"] if isinstance(l, dict) and isinstance(l.get("excite"), int)]
    quiet = lambda l: "muted or at zero level" in l and any(f in l for f in feeds)   # an excite lane at 0 is meant
    warnings = how.pop("notice") + [l for l in lines if not l.startswith("OK") and not any(h in l for h in hidden)
                                    and not quiet(l)]
    wav, probe = out / "take.wav", out / "probe.json"
    r = subprocess.run([str(LEV), "--render-wav", str(pj), str(wav), *(["--chain"] if how.pop("chain") else []),
                        "--loops", str(how["loops"]), "--tail", str(how["tail"]),
                        "--float32", "--probe", str(probe), "--probe-window", "pattern"], capture_output=True, text=True, timeout=180)
    if r.returncode != 0 or not wav.exists():
        return {"ok": False, "error": "the render failed: " + (r.stderr or r.stdout).strip()[:900]}
    return {"ok": True, "wav": str(wav), "warnings": warnings[:6], "lane_levels": lane_levels(probe, how["lanes"]), **how}


def lane_levels(probe, names):
    """Per sounding lane, from the instrument's own probe report: RMS, peak and centroid in its loudest pass."""
    try:
        series = json.loads(Path(probe).read_text())["time_series"]
    except (OSError, ValueError, KeyError):
        return []
    top = lambda v: max(v) if isinstance(v, list) else v
    out = []
    for i, slug in enumerate(names):
        best = None
        for w in series:
            t = w.get("taps", {}).get(f"lane{i + 1}")
            if t and not w.get("tail") and (best is None or top(t["rms_dbfs"]) > top(best["rms_dbfs"])):
                best = t
        if best and top(best["rms_dbfs"]) > -120:
            out.append({"lane": i, "machine": slug, "rms_dbfs": round(top(best["rms_dbfs"]), 1),
                        "peak_dbfs": round(top(best["peak_dbfs"]), 1), "centroid_hz": round(best["centroid_hz"])})
        else:
            out.append({"lane": i, "machine": slug, "silent": True})
    return out


KIND = {"audio": "a", "cv": "c", "gate": "g", "byte_bus": "b"}
# What the renderer refuses (checked at Leviathan 8fe69b6, every module played once through the room).
PATCH_LIMITS = {"bb_fan": "not available in renders yet", "es5505_chip": "not available in renders yet",
                "otis_capture": "not available in renders yet",
                "k2000_vast": "takes no audio input yet: cable only its pitch and gate",
                "pvx_voice": "takes no audio input yet: leave Ext Audio uncabled"}


def _tidy(v):
    """Floats to 5 significant digits, for reading."""
    if isinstance(v, float):
        return float(f"{v:.5g}")
    if isinstance(v, list):
        return [_tidy(x) for x in v]
    if isinstance(v, dict):
        return {k: _tidy(x) for k, x in v.items()}
    return v


def _ports(ps):
    return ", ".join(f"{p['name']}({KIND.get(p['kind'], p['kind'])})" for p in ps) or "none"


MANUAL_PATCH = """PATCH STUDIO: a modular graph that plays with the take (the etude's "patch" field)

"patch": {"nodes": [{"id": 1, "module": {"type": "delay", "params": {"beats": 0.75}}},
                    {"id": 2, "module": {"type": "gendyn"}}],
          "cables": [{"source": {"kind": "lane_audio", "lane": 0}, "dest": {"kind": "node_in", "node_id": 1, "port": 0}},
                     {"source": {"kind": "node_out", "node_id": 1, "port": 0}, "dest": {"kind": "master_aux_return"}},
                     {"source": {"kind": "lane_pitch", "lane": 1}, "dest": {"kind": "node_in", "node_id": 2, "port": 0}},
                     {"source": {"kind": "lane_gate", "lane": 1}, "dest": {"kind": "node_in", "node_id": 2, "port": 1}},
                     {"source": {"kind": "node_out", "node_id": 2, "port": 0}, "dest": {"kind": "lane_audio_return", "lane": 1}}],
          "lane_return_modes": {"1": "replace"},
          "aux_gain": 0.8}

- A node is {"id": a whole number 1-999, "module": {"type": ..., settings}}, optional "bypassed": true and "run_mode"
  ("composition", the default, follows the transport; "free" runs on its own). manual("patch:<type>") prints a
  module's ports, numbered from 0, and all its settings with their defaults. Give only the settings you change: the
  rest keep those defaults.
- A cable runs from a source to a destination of the same kind: audio (a), cv (c), gate (g) or byte_bus (b).
  Sources: lane_audio (a lane's sound, before its insert and fader), lane_pitch, lane_vel (c) and lane_gate (g) (that
  lane's notes, so a lane's notes can play a module), automation_z, automation_roll, automation_feedback (c, the
  performance row), transport_clock, transport_reset, transport_run, transport_fill (g), tracker_byte_bus,
  shader_return (b), kit_audio (a), and node_out {"node_id", "port"}.
  Destinations: node_in {"node_id", "port"}; lane_audio_return {"lane"} (audio back into that lane: its insert,
  fader, pan and sends then apply); master_aux_return (audio straight into the master, at aux_gain 0-2);
  lane_pitch_mod (c), lane_gate_override (g) and lane_byte_bus (b) on a lane.
- lane_return_modes, per lane: auto (the default: a lane whose own audio feeds the graph is replaced by its return,
  otherwise the return is added to it), sum (always added) or replace (the return replaces the lane's own voice). A
  lane whose voice comes only from the graph still needs a machine and its notes; pick any, and set replace.
- At most 16 nodes and 48 cables. Each coda lane adds 2 nodes and 5-6 cables of its own.
- The instrument checks the graph and reports anything it refuses: read the error, fix it, and play again.
- More: doc:MODULAR_PATCH_STUDIO, and the module's own document where manual("patch:<type>") names one.

MODULES (type: label; inputs; outputs; a=audio c=cv g=gate b=byte_bus)
"""

MANUAL_SONG = """SONGS: sections played in a chain (the etude's "song" field)

{"bpm": 120, "loops": 1, "tail": 2,
 "lanes": [{"machine": "kick", "level": 0.8}, {"machine": "sub"}, {"machine": "chrd", "pan": 0.2}],
 "song": {"sections": [{"rows": 16, "notes": {"0": [[0, 36], [8, 36]], "1": [[0, 40]]}},
                       {"bars": 2, "rate": "OneX", "swing": 0.55, "automation": {"z": 0.6},
                        "notes": {"0": [[0, 36], [4, 36], [8, 36], [12, 36]], "1": [[0, 43]], "2": [[0, 60], [16, 64]]}}],
          "chain": [0, 0, 1, 0]}}

- The lanes say what plays (machine, params, level, pan, sends, insert); with "song" they hold no notes.
- A section holds the notes, by lane index, written as in a lane's "notes" (locks, retrig, prob, a note's own
  machine...). It may set its own rows (1-64) or bars, rate, swing and automation; otherwise the etude's apply.
  Up to 16 sections.
- "chain" is the order the sections play in: 1-64 entries; without it each section plays once, in order.
- "loops" repeats the whole chain. The take is capped at 60 s, tail included.
- The lanes' machines, knobs and mix are the same in every section. A note's "lock" changes knobs for that note, and
  a note's "machine" plays it on another machine, so sections can still differ in sound."""

MANUAL_FX = """EFFECTS AND ROUTING

On a lane:
- "delay_send" 0-1 feeds the stereo delay. "extra": {"delay_mode": "slapback"} or {"delay_mode": "long_ping_pong"}.
- "fx_send" 0-1 feeds the BEND (the effects return). Shape it with "extra": {"bender_params": {"shift_norm": 0-1,
  "feedback": 0-1, "decay": 0-1 (keep it at 0.62 or under), "freeze": false}}, and trim its return with
  "extra": {"instruments": {"echo": {"space_level": 0-4}}} (default 1).
- "insert": {"kind": "chorus" | "phaser" | "ring_mod" | "off", "mix": 0.5, "rate": 0.3, "depth": 0.5, "tone": 0.5}
  is a stereo effect on the lane itself, before its fader, pan and sends. All four settings are 0-1.

On the whole mix:
- "extra": {"master_send": 0-1} sends the whole mix to the effects.
- Lane dynamics (compressor, drive, width and more per lane) and mastering: doc:LANE_DYNAMICS and doc:MASTERING; put
  their fields under "extra".

Through Patch Studio (manual("patch")): any lane's audio (source lane_audio) can run through modules (delay,
mn3209_chorus, drive, seance, dac_stage, crt_speaker, genesis_board, pickup_looper and the rest) and come back into a
lane (lane_audio_return, then that lane's insert, fader and sends apply) or go straight into the master
(master_aux_return, at aux_gain). A patch can also take a lane's notes (lane_pitch, lane_gate) to play its own
synthesis modules.

Stereo: see manual("stereo")."""


def manual(topic=""):
    topic = (topic or "").strip()
    ms = machines()
    if topic in ("", "index", "help"):
        return ("THE MANUAL. Topics: etude (the format you play in) · machines (all the sound machines) · <machine slug> "
                "(one machine's parameters) · stereo (placing voices left and right) · pack (the 16 samples) · quirks · limits · enums · fx · morph · optical · "
                "controls (control groups) · controls:<group> · patch (Patch Studio: modules and cables) · "
                "patch:<type> (one module) · song (sections and a chain) · writing (the project guide) · "
                "docs (other documents) · doc:<NAME> (a long one in parts: doc:<NAME>@6000)")
    if topic == "etude":
        return MANUAL_ETUDE
    if topic == "stereo":
        return MANUAL_STEREO
    if topic == "song":
        return MANUAL_SONG
    if topic == "fx":
        return MANUAL_FX + "\n\nLANE INSERTS (catalog)\n" + json.dumps(catalog("fx").get("fx"), indent=1)
    if topic == "patch":
        lines, seen = [], set()
        for m in patch_catalog()["modules"]:
            if m["type"] in seen:
                continue
            seen.add(m["type"])
            n = sum(1 for x in patch_catalog()["modules"] if x["type"] == m["type"])
            label = m["label"].split(" · ")[0] + (f" ({n} sources: patch:{m['type']})" if n > 1 else "")
            lines.append(f"{m['type']}: {label}; in {_ports(m['inputs'])}; out {_ports(m['outputs'])}"
                         + (f" [{PATCH_LIMITS[m['type']]}]" if m["type"] in PATCH_LIMITS else ""))
        return MANUAL_PATCH + "\n".join(lines)
    if topic.startswith("patch:"):
        t = topic[6:].strip()
        ms_ = [m for m in patch_catalog()["modules"] if m["type"] == t]
        if not ms_:
            return f"no module type {t!r}; see manual(\"patch\")"
        m = ms_[0]
        num = lambda ps: "; ".join(f"{i} {p['name']} ({p['kind']})" for i, p in enumerate(ps)) or "none"
        docs_ = CLONE / "docs"
        key = t.split("_")[0].lower()
        named = sorted(p.stem for p in docs_.glob("*.md") if key in p.stem.lower().split("_"))
        text = (f"{t}: {m['label']} ({m['group']})" + (f" [{PATCH_LIMITS[t]}]" if t in PATCH_LIMITS else "")
                + f"\ninputs: {num(m['inputs'])}\noutputs: {num(m['outputs'])}\n"
                f"settings, as the palette adds it (give only what you change):\n{json.dumps(_tidy(m['module']))}")
        if len(ms_) > 1:
            text += "\nother versions in the palette:\n" + "\n".join(f"- {x['label']}: {json.dumps(_tidy(x['module']))}" for x in ms_[1:])
        return text[:7000] + ("\nsee " + ", ".join(f"doc:{d}" for d in named) if named else "") + "; doc:MODULAR_PATCH_STUDIO"
    if topic == "machines":
        return "MACHINES (slug: name; parameters 0-7, coda 0-16)\n" + "\n".join(
            f"{m['slug']}: {m['name']}; " + ", ".join(p["label"] for p in m["params"]) for m in ms.values())
    if topic in ms:
        m = ms[topic]
        text = f"{m['slug']} ({m['name']}, badge {m['badge']}, id {m['id']})\n" + "\n".join(
            f"  {p['idx']} {p['label']}: default {p['default']:.2f}" for p in m["params"])
        about = m.get("about") if isinstance(m.get("about"), str) else None     # in full: the coda's runs past 1500
        extra = {k: v for k, v in m.items() if k not in ("slug", "name", "badge", "id", "params") + (("about",) if about else ())}
        return text + (f"\n{about}" if about else "") + ("\n" + json.dumps(extra)[:1500] if extra else "")
    if topic == "pack":
        rows = [json.loads(l) for l in PACK_INFO.read_text().splitlines() if l.strip()]
        return ('THE SAMPLE PACK ("pack": true; play on a "smpl" lane with {"row": r, "bank": n})\n' + "\n".join(
            f"  bank {i}: {r['file']} ({r['kind']}, {r['frames'] / r['sample_rate']:.2f} s"
            + (f", {r['fundamental_hz']:.0f} Hz, midi {r['nearest_midi_note']}" if r.get("fundamental_hz") else "") + ")"
            for i, r in enumerate(rows)))
    if topic in ("quirks", "limits", "enums", "fx", "morph", "optical"):
        d = catalog(topic)
        v = d.get(topic, d)
        return topic.upper() + "\n" + ("\n".join("- " + q for q in v) if isinstance(v, list) and all(isinstance(q, str) for q in v)
                                      else json.dumps(v, indent=1))[:6000]
    if topic.startswith("controls"):
        cs = catalog("controls")["controls"]
        if ":" not in topic:
            groups = {}
            for c in cs:
                groups[c["group"]] = groups.get(c["group"], 0) + 1
            return "CONTROL GROUPS (ask controls:<group>)\n" + ", ".join(f"{g} ({n})" for g, n in groups.items())
        g = topic.split(":", 1)[1].strip()
        rows = [c for c in cs if c["group"] == g]
        if not rows:
            return f"no control group {g!r}"
        return f"CONTROLS in {g}\n" + "\n".join(
            f"  {c['id_hex']} {c['key']}: {c['name']}, {c['min']}..{c['max']} {c.get('unit', '')}, default {c['default']}" for c in rows)[:6000]
    docs = CLONE / "docs"
    if topic == "writing":
        return (docs / "WRITING_PROJECTS.md").read_text()[:7200]
    if topic == "docs":
        return "DOCUMENTS (ask doc:<NAME>)\n" + ", ".join(sorted(p.stem for p in docs.glob("*.md")))
    if topic.startswith("doc:"):
        name, _, at = topic[4:].strip().partition("@")
        name = name.strip().removesuffix(".md")
        p = docs / f"{name}.md"
        if "/" in name or ".." in name or not p.is_file():
            return f"no document {name!r}; see manual(\"docs\")"
        t = p.read_text()
        start = int(at) if at.strip().isdigit() else 0
        part = t[start:start + 6000]
        more = (f"\n[characters {start}-{start + len(part)} of {len(t)}; the next part: doc:{name}@{start + 6000}]"
                if start + 6000 < len(t) else (f"\n[the end; characters {start}-{len(t)}]" if start else ""))
        return part + more
    return f"no manual topic {topic!r}. " + manual("")


if __name__ == "__main__":
    if sys.argv[1] == "manual":
        print(manual(sys.argv[2] if len(sys.argv) > 2 else ""))
    else:
        print(json.dumps(render(json.loads(Path(sys.argv[2]).read_text()), sys.argv[3]), indent=1))
