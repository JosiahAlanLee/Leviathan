#!/usr/bin/env python3
"""The knob atlas: what each Leviathan parameter does to the sound, found the way Beguš, Leban and Gero probe a
generator (Royal Society Open Science 13: 250829, 2026), but with the instrument's real controls.

    atlas.py OUT_DIR [--workers 6] [--points 9]

For every machine (silent ones left out) and each of its 8 parameters, the parameter is swept from 0 to 1 (both
extremes included) in six contexts ("units"): three note patterns with the other parameters at their defaults, and
three with the other parameters at random values. Leviathan renders each the same way every time, so the context
and the setting fix the sound. Each render is measured: loudness, brightness, low end, highs, peakiness, onsets,
sustain, noisiness and width.

An effect is kept only when three checks agree, for each parameter and measure:
  1. extremes: the mean change from 0 to 1 is at least a set step (2 dB, 0.3 octave, ...);
  2. contexts: at least 3 in 4 of the contexts change in that same direction;
  3. steps: at least 70% of the small steps along the sweep go that way (it moves in one direction).
A parameter whose measures swing by a lot but not in one direction is reported as "turning" (a selector, or a peak
in the middle). One that passes nothing in any context is "no measurable effect".
Writes OUT_DIR/runs.jsonl (every render), atlas.json and ATLAS.md.
"""
import argparse, json, math, os, random, subprocess, sys, tempfile
from collections import defaultdict
from multiprocessing import Pool
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import etude, hear                                                # noqa: E402
if os.environ.get("ATLAS_LEV"):                                   # render another build
    etude.LEV = Path(os.environ["ATLAS_LEV"])
ONLY = set(filter(None, os.environ.get("ATLAS_ONLY", "").split(",")))

SILENT = {"okit", "droid_granular", "droid_imprint"}
PATTERNS = {
    "A": [[0, 48, 100, 1.0], [8, 48, 100, 1.0]],                                       # two long notes, C3
    "B": [[r, 36, 110, 0.5] for r in range(0, 16, 2)],                                  # eighths, C2
    "C": [[0, 72, 90, 0.8], [4, 76, 90, 0.8], [8, 79, 90, 0.8], [12, 84, 90, 0.8]],     # high arpeggio
    "D": [[0, 60, 127, 0.3], [3, 55, 60, 0.3], [6, 62, 100, 0.3], [10, 57, 80, 0.3]],   # short notes, mixed velocity
}
UNITS = [("A", False), ("B", False), ("C", False), ("D", True), ("A", True), ("C", True)]   # (pattern, random others)
# measure: (step that counts, word when it goes up, word when it goes down, unit)
MEASURES = {
    "loudness": (2.0, "louder", "quieter", "dB"),
    "brightness": (0.3, "brighter", "darker", "oct"),
    "low_end": (0.08, "more low end", "less low end", ""),
    "highs": (0.04, "more highs", "fewer highs", ""),
    "peakiness": (2.0, "more peaky", "less peaky", "dB"),
    "onsets": (0.5, "more onsets", "fewer onsets", "/s"),
    "sustain": (0.08, "longer sustain", "shorter sustain", ""),
    "noisiness": (0.3, "noisier", "more tonal", "dec"),
    "width": (3.0, "wider", "narrower", "dB"),
}


def measure(wav):
    p = hear.profile(wav)
    if p["rms_dbfs"] < -70:
        return {"loudness": -80.0}
    a, sr = hear.read(wav)
    mid = a.mean(1)
    h = int(sr * 0.010)
    env = np.sqrt((np.lib.stride_tricks.sliding_window_view(mid, h)[::h] ** 2).mean(1)) + 1e-12
    edb = 20 * np.log10(env)
    n = 8192
    x = mid if len(mid) >= n else np.pad(mid, (0, n - len(mid)))
    P = (np.abs(np.fft.rfft(np.lib.stride_tricks.sliding_window_view(x, n)[::n // 2] * np.hanning(n), axis=1)) ** 2).mean(0)
    f = np.fft.rfftfreq(n, 1 / sr)
    band = P[(f >= 100) & (f < 12000)] + 1e-30
    out = {"loudness": p["rms_dbfs"], "brightness": math.log2(max(p["centroid_hz"], 20.0)),
           "low_end": p["sub"] + p["low"], "highs": p["high"] + p["air"], "peakiness": p["crest_db"],
           "onsets": p.get("onsets_per_s", 0.0), "sustain": float((edb > edb.max() - 30).mean()),
           "noisiness": float(np.log10(np.exp(np.log(band).mean()) / band.mean()))}
    if not p["mono"]:
        out["width"] = p["width_db"]
    return out


def job(args):
    slug, ui, pi, t, vals = args
    pat, _ = UNITS[ui]
    vals = list(vals); vals[pi] = t
    spec = {"bpm": 120, "rows": 16, "loops": 1,
            "lanes": [{"machine": slug, "params": vals, "level": 0.7, "notes": PATTERNS[pat]}]}
    if slug == "smpl":
        spec["pack"] = True
    with tempfile.TemporaryDirectory(dir=os.environ.get("ATLAS_TMP")) as d:
        try:
            project, how = etude.build(spec)
        except Exception as e:
            return {"machine": slug, "unit": ui, "param": pi, "t": t, "error": str(e)[:200]}
        pj, wav = Path(d) / "p.json", Path(d) / "a.wav"
        pj.write_text(json.dumps(project))
        r = subprocess.run([str(etude.LEV), "--render-wav", str(pj), str(wav), "--loops", "1", "--tail", str(how["tail"]),
                            "--float32"], capture_output=True, text=True, timeout=120)
        if r.returncode != 0 or not wav.exists():
            return {"machine": slug, "unit": ui, "param": pi, "t": t, "error": (r.stderr or r.stdout)[-200:]}
        return {"machine": slug, "unit": ui, "param": pi, "t": t, "m": measure(wav)}


def analyse(rows, ms, points):
    by = defaultdict(dict)
    for r in rows:
        if "m" in r:
            by[(r["machine"], r["param"], r["unit"])][r["t"]] = r["m"]
    ts = [i / (points - 1) for i in range(points)]
    atlas = {}
    for slug, m in ms.items():
        for p in m["params"]:
            pi, res = p["idx"], {}
            units = [by[(slug, pi, u)] for u in range(len(UNITS)) if len(by.get((slug, pi, u), {})) == points]
            for meas, (step, up, down, unit) in MEASURES.items():
                curves = [[u[t].get(meas) for t in ts] for u in units]
                curves = [c for c in curves if all(v is not None for v in c)]
                if len(curves) < 3:
                    continue
                C = np.array(curves)
                d = C[:, -1] - C[:, 0]
                ate = float(d.mean())
                sign = np.sign(ate) or 1.0
                agree = float(np.mean((np.sign(d) == sign) & (np.abs(d) >= step / 2)))
                steps = np.diff(C, axis=1).ravel()
                moving = steps[np.abs(steps) > step / 10]
                mono = float(np.mean(np.sign(moving) == sign)) if len(moving) else 1.0
                rng = C.max(1) - C.min(1)
                if abs(ate) >= step and agree >= 0.75 and mono >= 0.7:
                    kind = "solid"
                elif float(np.mean(rng >= step)) >= 0.75 and rng.mean() >= 1.5 * step:
                    kind = "turning" if abs(ate) < step or mono < 0.7 else "mixed"
                elif abs(ate) >= step:
                    kind = "mixed"
                else:
                    continue
                res[meas] = {"kind": kind, "ate": round(ate, 3), "agree": round(agree, 2), "one_way": round(mono, 2),
                             "range": round(float(rng.mean()), 3), "contexts": len(curves),
                             "word": up if ate > 0 else down, "unit": unit}
            atlas.setdefault(slug, {})[p["label"]] = {"idx": pi, "default": round(p["default"], 3),
                                                     "contexts": len(units), "effects": res}
    return atlas


def words(eff):
    solid = sorted(((k, v) for k, v in eff.items() if v["kind"] == "solid"), key=lambda kv: -abs(kv[1]["ate"]) / MEASURES[kv[0]][0])
    turn = [k for k, v in eff.items() if v["kind"] == "turning"]
    mixed = [k for k, v in eff.items() if v["kind"] == "mixed"]
    bits = []
    for k, v in solid:
        amt = f"{v['ate']:+.1f} {v['unit']}".strip() if v["unit"] in ("dB", "oct", "/s") else f"{v['ate']:+.2f}"
        bits.append(f"{v['word']} ({amt})")
    s = ", ".join(bits)
    if turn:
        s += ("; " if s else "") + "changes " + ", ".join(turn) + " but not in one direction"
    if mixed:
        s += ("; " if s else "") + "moves " + ", ".join(mixed) + " differently in different contexts"
    return s or "no measurable effect in these contexts"


def main():
    ap = argparse.ArgumentParser(); ap.add_argument("out"); ap.add_argument("--workers", type=int, default=6)
    ap.add_argument("--points", type=int, default=9); a = ap.parse_args()
    out = Path(a.out); out.mkdir(parents=True, exist_ok=True)
    ms = {k: v for k, v in etude.machines().items() if k not in SILENT and (not ONLY or k in ONLY)}
    jobs = []
    for slug, m in sorted(ms.items()):
        rng = random.Random(slug)
        for ui, (_, rand) in enumerate(UNITS):
            base = [round(rng.uniform(0.1, 0.9), 3) if rand else p["default"] for p in m["params"]]
            for p in m["params"]:
                for k in range(a.points):
                    jobs.append((slug, ui, p["idx"], k / (a.points - 1), tuple(base)))
    print(f"[atlas] {len(ms)} machines, {len(jobs)} renders on {a.workers} workers", flush=True)
    rows = []
    with Pool(a.workers) as pool, open(out / "runs.jsonl", "w") as fh:
        for i, r in enumerate(pool.imap_unordered(job, jobs, chunksize=8)):
            rows.append(r); fh.write(json.dumps(r) + "\n")
            if (i + 1) % 1000 == 0:
                print(f"[atlas] {i + 1}/{len(jobs)}", flush=True)
    errs = [r for r in rows if "error" in r]
    atlas = analyse(rows, ms, a.points)
    (out / "atlas.json").write_text(json.dumps(atlas, indent=1))
    n_par = sum(len(v) for v in atlas.values())
    dead = [(s, l) for s, ps in atlas.items() for l, v in ps.items() if not v["effects"]]
    L = ["# Leviathan knob atlas", "",
         f"What each parameter does to the sound, measured on {len(atlas)} machines ({n_par} parameters). Each parameter "
         f"was swept from 0 to 1 in {a.points} steps in six contexts (three note patterns with the other parameters at "
         "their defaults, three with them at random values), and each render measured. An effect is listed only when "
         "the change from 0 to 1 is big enough, at least 3 in 4 contexts agree on its direction, and the sweep moves "
         "that way most of the time. Amounts are the mean change from 0 to 1.", "",
         f"{len(dead)} parameters showed no measurable effect in these contexts; {len(errs)} renders failed.", ""]
    for slug in sorted(atlas):
        L += [f"## {ms[slug]['name']} ({slug})", ""]
        for lab, v in sorted(atlas[slug].items(), key=lambda kv: kv[1]["idx"]):
            L.append(f"- **{lab}** (default {v['default']}): {words(v['effects'])}")
        L.append("")
    (out / "ATLAS.md").write_text("\n".join(L))
    print(f"[atlas] done: {n_par} parameters, {len(dead)} with no measurable effect, {len(errs)} failed renders", flush=True)


if __name__ == "__main__":
    main()
