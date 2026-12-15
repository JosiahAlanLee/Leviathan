"""Render six synthetic percussion lanes and their MIDI and stroke maps."""

import csv
import mido
import numpy as np
from scipy import signal

sr = 48000
rng = np.random.default_rng(4419)
# Each row is a cycle. Uppercase indicates a stronger stroke. Dash = rest.
# Lanes: low hand, upper hand, wood, iron, shaker, answer drum.
lines = [
    ["S-tS-tSBBms-BB-B"],
    ["Bm-mHtm-B-mmHtO-"],
    ["W--w--W---w--w--"],
    ["I--i--i-I--i--i-"],
    ["R-r-R-rrR-r-R-rr"],
    ["--o--b---o-s--m-", "-b---o--s--o--m-", "--o-m--b--o--s--", "-o--o--m-o--s-O-"],
]
names = ["Low skin", "Upper skin", "Wood", "Iron", "Rattle", "Answer"]
pan = [-0.09, 0.34, -0.45, 0.39, -0.26, -0.31]
amps = [0.42, 0.218, 0.074, 0.105, 0.091, 0.22]
hits = []
frame = 0
tick = 0
mid = mido.MidiFile(ticks_per_beat=960)
meta = mid.add_track("Petwo")
last = 0
pitch = [
    {"b": 64, "o": 64, "m": 45, "s": 45, "c": 45, "d": 64, "h": 45, "t": 45},
    {"b": 63, "o": 63, "m": 62, "s": 62, "c": 62, "d": 63, "h": 62, "t": 62},
    {"w": 75},
    {"i": 56},
    {"r": 70},
    {"b": 61, "o": 60, "m": 60, "s": 60},
]
name, bars, pulses = "Ezili Danto", 96, 16
dt = 7200000 / 1333
tempo = round(1e6 * pulses * dt / (4 * sr))
meta.append(mido.MetaMessage("set_tempo", tempo=tempo, time=tick - last))
last = tick
meta.append(mido.MetaMessage("marker", text=name, time=0))
for bar in range(bars):
    br = bar % 8 == 7
    for lane, parts in enumerate(lines):
        line = parts[bar % len(parts)]
        assert len(line) == pulses, line
        # Support, then soloist. Leave the bell exposed at the joins.
        enter = [1, 0, 0, 3, 0, 6][lane]
        if bar < enter:
            continue
        if 44 <= bar < 48 and lane not in [1, 4]:
            continue
        if 48 <= bar < 52 and lane in (2, 3, 5):
            continue
        if 92 <= bar and lane in (2, 3, 4, 5):
            continue
        if bar == bars - 1 and lane in (2, 4, 5):
            continue
        if bar in (15, 23, 31, 39, 55, 63, 71, 79, 87) and lane == 5:
            line = "b-os-o-m-s-oo-SO"
        for j, c in enumerate(line):
            if c == "-":
                continue
            if bar == bars - 1 and j >= pulses // 2:
                continue
            if br and j >= pulses * 3 // 4 and lane in (1, 2, 4):
                continue
            if lane == 2 and bar % 8 < 4:
                continue
            if lane == 3 and bar % 8 < 4:
                continue
            if lane == 5 and bar % 4 == 2:
                continue
            if lane == 4 and bar % 8 == 0 and j % 2:
                continue
            if lane == 0 and br and j >= pulses - 3:
                continue
            value = (1 if c.isupper() else 0.6) * rng.uniform(0.89, 1.06)
            if bar % 8 == 0 and j == 0:
                value *= 1.08
            displacement = ([1, 3, -4, 0, -2, 5][lane] + rng.normal(0, 1.65)) * 0.001
            hits.append(
                (
                    max(0, round(frame + j * dt + displacement * sr)),
                    round(tick + j * 3840 / pulses + displacement * 960e6 / tempo),
                    lane,
                    c.lower(),
                    value,
                )
            )
        if br and lane == 0 and bar < bars - 1:
            for z, c in enumerate(["o", "s", "o", "m", "b"]):
                j = pulses - 3 + z * 0.5
                hits.append(
                    (
                        int(frame + j * dt),
                        round(tick + j * 3840 / pulses),
                        0,
                        c,
                        [0.82, 0.63, 0.89, 0.65, 1.1][z],
                    )
                )
    frame += pulses * dt
    tick += 3840
frame = round(frame)
meta.append(mido.MetaMessage("end_of_track", time=tick - last))
hits.sort()
with open("Strokes.csv", "w") as f:
    w = csv.writer(f)
    w.writerow(["frame_48k", "midi_tick", "section", "lane", "stroke", "amplitude"])
    for pos, tt, lane, c, v in hits:
        w.writerow([pos, max(0, tt), "Ezili Danto", names[lane], c, round(v, 5)])
for track_id, name in enumerate(names):
    track = mid.add_track(name)
    last = 0
    for _, tt, lane, c, v in hits:
        if lane != track_id:
            continue
        tt = max(last, tt)
        note = pitch[lane][c]
        track.append(
            mido.Message(
                "note_on",
                channel=9,
                note=note,
                velocity=min(127, round(107 * v)),
                time=tt - last,
            )
        )
        track.append(mido.Message("note_off", channel=9, note=note, time=65))
        last = tt + 65
    track.append(mido.MetaMessage("end_of_track", time=tick - last))
mid.save("Petwo.mid")
print(len(hits), frame / sr, mid.length, flush=True)


# Small banks of modal drum strikes. The noise is generated, no recordings.
def strike(lane, c):
    length = [0.67, 0.33, 0.1, 0.39, 0.098, 0.42][lane]
    t = np.arange(int(sr * length), dtype=np.float32) / sr
    noise = rng.standard_normal(t.size, dtype=np.float32)

    def bp(a, b):
        return signal.sosfilt(
            signal.butter(2, [a, b], btype="bandpass", fs=sr, output="sos"), noise
        )

    det = rng.uniform(0.978, 1.022)
    if lane == 4:
        return bp(3900, 13700) * np.minimum(1, t * 95) * np.exp(-t * 47) * 0.67
    if lane == 3:
        f = 740 * det
        return (
            sum(
                g * np.sin(6.283185 * f * r * t) * np.exp(-t * k)
                for g, r, k in [
                    (1, 1, 22),
                    (0.64, 1.47, 17),
                    (0.44, 2.53, 29),
                    (0.26, 3.19, 43),
                    (0.24, 5.42, 72),
                ]
            )
            * 0.55
            + 0.43 * bp(1800, 9100) * np.exp(-t * 200)
        ) * np.minimum(1, t * 8200)
    if lane == 2:
        return (
            (np.sin(t * 9920 * det) + 0.6 * np.sin(t * 16444 * det)) * np.exp(-t * 98)
            + bp(890, 6500) * np.exp(-t * 290)
        ) * 0.6
    f = (108 if lane == 0 else 190 if lane == 1 else 145) * det
    stretch, dec, amp, edge = {
        "o": (1.0, 11, 0.9, 0.31),
        "b": (0.68, 8, 1.0, 0.11),
        "s": (1.32, 26, 0.65, 1.25),
        "m": (0.93, 43, 0.43, 0.36),
        "c": (1.07, 21, 0.81, 0.71),
        "h": (0.88, 36, 0.51, 0.43),
        "d": (0.78, 9, 1.0, 0.7),
        "t": (1.16, 31, 0.59, 0.63),
    }[c]
    f *= stretch
    if lane:
        dec *= 1.33
    phase = 6.283185 * (f * t + 0.0032 * f * (1 - np.exp(-t * 61)))
    modes = [
        (1, 1, 1),
        (1.59, 0.23 + 0.31 * edge, 1.63),
        (2.14, 0.22 + 0.2 * edge, 1.9),
        (2.37, 0.11, 1.43),
        (3.31, 0.18 * edge, 2),
        (4.21, 0.15 * edge, 3.1),
    ]
    u = sum(np.sin(r * phase) * a * np.exp(-t * dec * q) for r, a, q in modes)
    u += edge * (
        (1.3 * bp(730, 7500) + 0.55 * bp(3000, 11000)) * np.exp(-t * 119)
        + 0.24 * np.sin(t * 4180) * np.exp(-t * 60)
    )
    u += 0.17 * bp(90, 710) * np.exp(-t * 57)
    if lane == 0 and c in "bd":
        u += 0.46 * np.sin(6.283185 * 55 * t) * np.exp(-t * 6.5)
    return amp * np.tanh(1.12 * u) * np.minimum(1, t * 2400)


dr = np.zeros((frame, 2), np.float32)
cache = {}
for pos, _, lane, c, v in hits:
    key = (lane, c, int(rng.integers(0, 7)))
    if key not in cache:
        cache[key] = strike(lane, c).astype("f")
    u = cache[key]
    bal = pan[lane]
    for ch, side in enumerate([-1, 1]):
        i = pos + max(0, int(-bal * side * 33))
        dr[i : i + len(u), ch] += u * (amps[lane] * v * (1 + side * bal) ** 0.5)
# Early wall reflections and a short diffuse room.
for ch in range(2):
    t = np.arange(sr, dtype="f") / sr
    ir = rng.standard_normal(sr, dtype=np.float32) * np.exp(-t * 6.8) * 0.0043
    ir[:820] = 0
    ir[[951, 1571, 2321, 3097] + np.array([21, -70, 81, 122]) * ch] += [
        0.132,
        -0.088,
        0.074,
        0.056,
    ]
    dr[:, ch] += signal.oaconvolve(dr[:, ch], ir)[:frame]
dr = signal.sosfilt(
    signal.butter(2, 35, fs=sr, btype="highpass", output="sos"), dr, axis=0
).astype("f")
dr.astype("<f4").tofile("drums.raw")
