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
    "params": {"1": 0.6, "Cutoff": 0.4},  the lane's 8 sound parameters, by index 0-7 or by label; the rest stay at
                                          the machine's defaults. A list of 8 numbers also works. All are 0-1.
    "level": 0.7, "pan": 0.0,             level 0-1.25 (keep the sum over lanes under 4.5), pan -1 (left) .. +1 (right)
    "delay_send": 0.0, "fx_send": 0.0,    0-1. Pan and the sends are what make a take stereo: see manual("stereo")
    "notes": [[0, 48], [4, 51, 110, 0.8],              [row, midi, velocity (1-127, default 100), gate (0-1, default 0.5)]
              {"row": 8, "midi": 55, "vel": 90, "gate": 0.5,
               "lock": {"2": 0.9},       per-note parameter locks: this note only, parameter index -> value
               "retrig": 1, "micro": 0, "prob": 100, "machine": "sub"}]}],   "machine" plays this one note on another machine
 "automation": {"z": 0.2, "roll": 0.0, "feedback": 0.4},   the pattern's performance row (one object for all rows, or a list per row)
 "pack": false,         true loads the 16-sample pack into the extended sampler: see manual("pack")
 "sampler_window": "off",   off, trim, slices4, slices8, slices16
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


def machines():
    return {m["slug"]: m for m in catalog("machines")["machines"]}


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
    if given is None:
        return vals
    if isinstance(given, list):
        if len(given) != 8:
            raise Bad(f"params as a list needs 8 numbers, got {len(given)}")
        return [_num(v, 0, 1, "a parameter") for v in given]
    squash = lambda x: re.sub(r"[^a-z0-9]", "", str(x).lower())
    labels = {squash(p["label"]): p["idx"] for p in m["params"]}
    for k, v in given.items():
        pk = re.fullmatch(r"p(\d)", squash(k))
        idx = int(k) if str(k).isdigit() else int(pk.group(1)) if pk else labels.get(squash(k))
        if idx is None and len(squash(k)) >= 3:                  # a short form such as "Reso", when only one label fits
            fits = [i for lab, i in labels.items() if lab.startswith(squash(k))]
            idx = fits[0] if len(fits) == 1 else None
        if idx is None or not 0 <= idx < 8:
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
        if n["machine"] not in ms:
            raise Bad(f"unknown machine {n['machine']!r}")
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
    if not any(isinstance(l, dict) and l.get("notes") for l in spec["lanes"]):
        spec["lanes"] = [dict(l, notes=[[0, 48]]) if isinstance(l, dict) else l for l in spec["lanes"]]
        notice.append("No notes were given, so each lane played one note (midi 48) on row 0.")
    known = {"bpm", "rows", "loops", "tail", "rate", "swing", "lanes", "automation", "pack", "sampler_window", "extra"}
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
    seconds = rows * 0.25 / RATES[rate] * 60 / bpm
    while loops > 1 and seconds * loops + tail > MAX_SECONDS:
        loops -= 1
    if seconds + tail > MAX_SECONDS:
        raise Bad(f"one pass is {seconds:.0f} s; keep a take under {MAX_SECONDS:.0f} s")
    channels, patches, lanes, names = [], [], [], []
    for i in range(LANES):
        ln = spec["lanes"][i] if i < len(spec["lanes"]) else None
        cells = [_empty() for _ in range(ROWS)]
        if ln is None:
            channels.append({"level": 0.0, "pan": 0.0, "delay_send": 0.0, "fx_send": 0.0})
            patches.append({"machine": "kick", "params": [p["default"] for p in ms["kick"]["params"]]})
            lanes.append(cells)
            continue
        if not isinstance(ln, dict) or ln.get("machine") not in ms:
            raise Bad(f"lane {i}: unknown machine {ln.get('machine') if isinstance(ln, dict) else ln!r}; the machines are " + ", ".join(ms))
        extra = set(ln) - {"machine", "params", "level", "pan", "delay_send", "fx_send", "notes"}
        if extra:
            raise Bad(f"lane {i}: unknown fields {sorted(extra)}")
        m = ms[ln["machine"]]
        names.append(m["slug"])
        patches.append({"machine": m["slug"], "params": _params(m, ln.get("params"))})
        channels.append({"level": _num(ln.get("level", 0.7), 0, 1.25, "level"), "pan": _num(ln.get("pan", 0), -1, 1, "pan"),
                         "delay_send": _num(ln.get("delay_send", 0), 0, 1, "delay_send"),
                         "fx_send": _num(ln.get("fx_send", 0), 0, 1, "fx_send")})
        for n in ln.get("notes") or []:
            row, cell = _cell(n, ms, window)
            if row >= rows:
                raise Bad(f"lane {i}: a note on row {row}, but only rows 0-{rows - 1} are played")
            cells[row] = cell
        lanes.append(cells)
    if not any(c["active"] for l in lanes for c in l):
        raise Bad("the etude has no notes")
    auto = spec.get("automation") or {}
    if isinstance(auto, dict):
        auto = [auto] * ROWS
    if not isinstance(auto, list) or not all(isinstance(a, dict) and set(a) <= set(AUTO) for a in auto):
        raise Bad(f"automation is an object (or a list of objects) with any of {list(AUTO)}")
    auto = [{**AUTO, **(auto[r] if r < len(auto) else auto[-1] if auto else {})} for r in range(ROWS)]
    pattern = {"length": rows, "rate": rate, "lanes": lanes, "automation": auto}
    if "swing" in spec:
        pattern["swing"] = _num(spec["swing"], 0.5, 0.75, "swing")
    project = {"version": 5, "bpm": bpm, "channels": channels, "lane_patches": patches, "patterns": [pattern],
               "selected_pattern": 0, "chain": [0], "sample_banks": [None] * 4, "instruments": {"sampler_window": window}}
    if spec.get("pack"):
        project["instruments"]["extended_sampler"] = json.loads(PACK_PROJECT.read_text())["instruments"]["extended_sampler"]
    if spec.get("extra"):
        if not isinstance(spec["extra"], dict) or set(spec["extra"]) & {"patterns", "chain", "selected_pattern", "version"}:
            raise Bad('"extra" is an object of project fields other than patterns, chain, selected_pattern and version')
        _merge(project, spec["extra"])
    return project, {"loops": loops, "tail": tail, "seconds": round(seconds * loops, 2), "lanes": names, "notice": notice}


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
    warnings = how.pop("notice") + [l for l in lines if not l.startswith("OK")]
    wav, probe = out / "take.wav", out / "probe.json"
    r = subprocess.run([str(LEV), "--render-wav", str(pj), str(wav), "--loops", str(how["loops"]), "--tail", str(how["tail"]),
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


def manual(topic=""):
    topic = (topic or "").strip()
    ms = machines()
    if topic in ("", "index", "help"):
        return ("THE MANUAL. Topics: etude (the format you play in) · machines (all the sound machines) · <machine slug> "
                "(one machine's parameters) · stereo (placing voices left and right) · pack (the 16 samples) · quirks · limits · enums · fx · morph · optical · "
                "controls (control groups) · controls:<group> · writing (the project guide) · docs (other documents) · "
                "doc:<NAME>")
    if topic == "etude":
        return MANUAL_ETUDE
    if topic == "stereo":
        return MANUAL_STEREO
    if topic == "machines":
        return "MACHINES (slug: name; parameters 0-7)\n" + "\n".join(
            f"{m['slug']}: {m['name']}; " + ", ".join(p["label"] for p in m["params"]) for m in ms.values())
    if topic in ms:
        m = ms[topic]
        text = f"{m['slug']} ({m['name']}, badge {m['badge']}, id {m['id']})\n" + "\n".join(
            f"  {p['idx']} {p['label']}: default {p['default']:.2f}" for p in m["params"])
        extra = {k: v for k, v in m.items() if k not in ("slug", "name", "badge", "id", "params")}
        return text + ("\n" + json.dumps(extra)[:1500] if extra else "")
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
        name = topic[4:].strip().removesuffix(".md")
        p = docs / f"{name}.md"
        if "/" in name or ".." in name or not p.is_file():
            return f"no document {name!r}; see manual(\"docs\")"
        t = p.read_text()
        return t[:6000] + (f"\n[cut: {len(t)} characters in all]" if len(t) > 6000 else "")
    return f"no manual topic {topic!r}. " + manual("")


if __name__ == "__main__":
    if sys.argv[1] == "manual":
        print(manual(sys.argv[2] if len(sys.argv) > 2 else ""))
    else:
        print(json.dumps(render(json.loads(Path(sys.argv[2]).read_text()), sys.argv[3]), indent=1))
