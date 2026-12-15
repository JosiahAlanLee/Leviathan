"""Apply the source dynamics, write MIDI glides, and mix the two duets."""

import ast
import re
import subprocess as sp
import mido
import numpy as np
from scipy import signal

sr = 48000
# Stretch the original 106 2/3 BPM envelopes to 133.3 BPM.
ratio = 3200 / 3999


def f(j):
    return round(j * 14400000 / 1333)


src = np.memmap("banks", "<f4", "r", shape=(4, f(320), 2))
# Per-voice RMS calibration measured on the original four Sigil banks.
levels = np.array(
    [
        0.08891966938972473,
        0.08891834318637848,
        0.08891677111387253,
        0.08889666944742203,
    ],
    dtype="f",
)
lines = open("events").readlines()
rows = [
    re.findall(r"\[[^\]]+\]", left)
    for left in lines
    if left.split() and left.split()[0] in ("CZNS", "XCZ", "TOTT", "ATO")
]
melody, notes = [
    np.array([ast.literal_eval(row[i]) for row in rows]).reshape(4, 320)
    for i in range(2)
]
triggers = [
    int(left.split()[2]) + int(left.split()[3])
    for left in lines
    if left.startswith("cycle")
]
assert triggers == [8, 16, 53, 141]

assert set((melody.ravel() - 45) % 12) == {0, 2, 4, 6, 7, 9, 11}
# Source contour drives dynamics even where Yaman changes the pitch.
song = mido.MidiFile("Petwo.mid")
song.tracks[0].name = "Yaman / Petwo"
x = np.empty_like(src)
for i in range(4):
    a = x[i]
    track = song.add_track(["CZNS", "XCZ", "TOTT", "ATO"][i])
    channel = i * 2
    end = 0
    for ctl, val in [(101, 0), (100, 0), (6, 6), (38, 0), (101, 127), (100, 127)]:
        track.append(
            mido.Message("control_change", control=ctl, value=val, channel=channel)
        )
    for j in range(320):
        raw = src[i, f(j) : f(j + 1)]
        t = np.arange(len(raw)) / sr / ratio
        g, k = divmod(j, 16)
        repeat = j > 0 and notes[i, j] == notes[i, j - 1]
        leap = abs(notes[i, j] - notes[i, j - 1]) if j else 0
        strength = (
            [
                1,
                0.35,
                0.59,
                0.27,
                0.76,
                0.32,
                0.64,
                0.43,
                0.88,
                0.35,
                0.55,
                0.39,
                0.71,
                0.3,
                0.67,
                0.48,
            ]
            if i % 2 == 0
            else [
                0.83,
                0.41,
                0.34,
                0.88,
                0.33,
                0.42,
                0.75,
                0.34,
                0.49,
                0.94,
                0.28,
                0.5,
                0.79,
                0.33,
                0.45,
                0.67,
            ]
        )[k]
        if repeat and k % 4:
            strength *= 0.65
        strength = np.clip(
            strength
            + 0.13 * (leap >= 4)
            + 0.09 * np.sin(2 * np.pi * (j / 32 + i * 0.21)),
            0.11,
            1,
        )
        peak = 1.48 * strength**0.92
        attack = 0.0012 + 0.015 * (1 - strength) ** 2
        decay = 0.035 + 0.124 * strength**1.6
        gate = 0.041 + 0.155 * strength
        release = 0.018 + 0.044 * strength
        note = int(melody[i, j])
        at = (
            (i // 2) * 192 * 960
            + (j + (64 if i % 2 or j >= 64 else 0)) * 480
            + (240 if i % 2 and j >= 64 else 0)
        )
        step = int(melody[i, j - 1]) - note if j else 0
        bend = 0 < abs(step) <= 5 and (k % 4 in [1, 2] or note % 12 == 1)
        track.append(
            mido.Message(
                "pitchwheel",
                pitch=round(8192 * step / 6) if bend else 0,
                channel=channel,
                time=at - end,
            )
        )
        track.append(
            mido.Message(
                "note_on",
                channel=channel,
                note=note,
                velocity=round(118 * strength**0.92),
            )
        )
        dur = min(max(116, round(gate * 960 / 0.5625)), (i // 2 + 1) * 192 * 960 - at)
        if bend:
            for n in range(1, 17):
                frac = n / 16
                track.append(
                    mido.Message(
                        "pitchwheel",
                        pitch=round(
                            8192 * step / 6 * (1 - frac * frac * (3 - 2 * frac))
                        ),
                        channel=channel,
                        time=7,
                    )
                )
        track.append(
            mido.Message("note_off", channel=channel, note=note, time=dur - 112 * bend)
        )
        end = at + dur
        env = (
            peak
            * (1 - np.exp(-t / attack))
            * np.exp(-t / decay - np.maximum(t - gate, 0) / release)
        )
        env *= np.minimum(1, (0.28125 - t) / 0.018) ** 2
        a[f(j) : f(j + 1)] = np.tanh(raw * env[:, None])
    track.append(mido.MetaMessage("end_of_track", time=384 * 960 - end))
    ref = levels[i] / a.std()
    a *= ref
assert all(sum(msg.time for msg in tr) == 384 * 960 for tr in song.tracks)
song.save("Yaman-Petwo.mid")
dr = np.fromfile("drums.raw", "<f4").reshape(-1, 2)
assert len(dr) == f(768)
rng = np.random.default_rng(490)


def duet(i):
    a, b = x[i : i + 2]
    L = f(384)
    left = np.zeros((L, 2), "f")
    r = left.copy()
    left[: f(64)] = a[: f(64)]
    r[f(64) : f(64) * 2] = b[: f(64)]
    for v, u, off in [(left, a, 0), (r, b, 0.5)]:
        k = f(128 + off)
        n = min(L - k, len(u) - f(64))
        v[k : k + n] = u[f(64) : f(64) + n]
    t = np.arange(L, dtype="f") / sr / ratio

    def ride(a, pts):
        a *= np.interp(t, *zip(*pts)).astype("f")[:, None]

    ride(
        left,
        [
            (0, 1.4),
            (35, 1.4),
            (36, 1),
            (54, 1.2),
            (72, 0.5),
            (81, 0.94),
            (99, 0.77),
            (108, 0),
        ],
    )
    ride(
        r,
        [
            (0, 1.4),
            (35.9, 1.4),
            (36, 0.82),
            (54, 0.61),
            (72, 1.3),
            (81, 0.84),
            (99, 1),
            (108, 0),
        ],
    )
    dry = left * [1.12, 0.62] + r * [0.62, 1.12]
    wet = np.zeros_like(left)
    for j in range(1, 10):
        for c in range(2):
            k = f((8 * (j // 2) + (3 + 2 * c) * (j % 2)) / 2)
            wet[k:, c] += 0.58**j * dry[:-k, (c + j) % 2]
    wet = signal.sosfilt(
        signal.butter(2, [230, 3100], fs=sr, btype="bandpass", output="sos"),
        wet,
        axis=0,
    ).astype("f")
    for c in range(2):
        tt = np.arange(sr * 6, dtype="f") / sr
        ir = signal.sosfilt(
            signal.butter(2, [220, 5200], fs=sr, btype="bandpass", output="sos"),
            rng.standard_normal(len(tt)),
        ).astype("f")
        ir *= np.clip((tt - 0.054) * 14, 0, 1) * np.exp(-tt * 1.15)
        ir /= np.linalg.norm(ir)
        wet[:, c] += 0.36 * signal.oaconvolve(dry[:, c].astype("f"), ir)[: len(t)]
    ride(
        wet,
        [
            (0, 0.2),
            (17, 0.86),
            (35, 1),
            (36, 0.7),
            (72, 1),
            (90, 0.74),
            (103, 1),
            (108, 0),
        ],
    )
    if i == 0:
        d = dr[:L].copy()
        ride(
            d,
            [
                (0, 0.63),
                (8, 0.85),
                (35, 0.85),
                (36, 0.94),
                (88, 0.94),
                (99, 0.74),
                (108, 0.76),
            ],
        )
    else:
        d = dr[L:].copy()
        ride(
            d,
            [
                (0, 0.76),
                (12, 0.88),
                (35, 0.86),
                (36, 0.94),
                (97, 0.94),
                (104, 0.76),
                (108, 0),
            ],
        )
    assert len(d) == len(dry)
    return (
        0.862
        * np.tanh(
            1.48
            * (d + (dry + wet) * (1 - 0.17 * np.exp(-np.mod(t, 0.5625) * 14))[:, None])
        )
    ).astype("f")


def meter(a):
    msg = (
        sp.run(
            "ffmpeg -hide_banner -f f32le -ar 48000 -ac 2 -i - -af ebur128=peak=true -f null -".split(),
            input=a.astype("<f4").tobytes(),
            stderr=sp.PIPE,
            check=True,
        )
        .stderr.decode()
        .split("Summary:")[-1]
    )
    return float(re.search(r"I:\s+(-?[.0-9]+)", msg)[1]), float(
        re.search(r"Peak:\s+(-?[.0-9]+)", msg)[1]
    )


def save(name, a, flac=False):
    cmd = "ffmpeg -loglevel error -y -f f32le -ar 48000 -ac 2 -i - "
    if flac:
        cmd += "-c:a flac -sample_fmt s32 -bits_per_raw_sample 24 " + name + ".flac "
    sp.run(
        (cmd + "-c:a libmp3lame -b:a 320k " + name + ".mp3").split(),
        input=a.astype("<f4").tobytes(),
        check=True,
    )


mix = np.concatenate([duet(0), duet(2)])
print("Master", meter(mix), flush=True)
save("Yaman-Petwo", mix, True)
