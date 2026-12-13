#!/usr/bin/env python3
"""Hearing for Leviathan renders: MERT features (the ears' recipe) and a spectrum profile.

MERT recipe (pipeline/ears/listen_feats_pc.py): MERT-v1-330M, 24 kHz mono, hidden layers 6..18 averaged, frames
average-pooled into 8 contiguous segments -> [8, 1024] per window. Windows: the middle 30 s, then consecutive 30 s
windows from 0 s (a last partial window is kept if >= 10 s). Clips shorter than 30 s are looped to 30 s, as the
sample pack was.

    hear.py feats OUT_DIR TRACK=WAV [TRACK=WAV ...]     writes X_renders.npy + renders.jsonl (listen.py's input)
    hear.py profile WAV [WAV ...]                        prints the spectrum profile as JSON lines
"""
import json, sys
from math import gcd
from pathlib import Path

import numpy as np

SR, K, SEG = 24000, 8, 30.0
BANDS = [("sub", 0, 60), ("low", 60, 250), ("lowmid", 250, 2000), ("high", 2000, 8000), ("air", 8000, 1e9)]


def read(path):
    import soundfile as sf
    a, sr = sf.read(str(path), dtype="float32", always_2d=True)
    return a, sr


def mono24(path):
    from scipy.signal import resample_poly
    a, sr = read(path)
    m = a.mean(1)
    if sr != SR:
        g = gcd(SR, sr)
        m = resample_poly(m, SR // g, sr // g).astype(np.float32)
    return m


def side24(path):
    """The sides alone: (left - right) / 2 at 24 kHz. None for a one-channel file."""
    from scipy.signal import resample_poly
    a, sr = read(path)
    if a.shape[1] < 2:
        return None
    m = (a[:, 0] - a[:, 1]) / 2
    if sr != SR:
        g = gcd(SR, sr)
        m = resample_poly(m, SR // g, sr // g).astype(np.float32)
    return m


def windows(a):
    n = int(SEG * SR)
    if len(a) < n:                                   # short practice clips: loop to fill the listening window
        return [("mid", np.tile(a, int(np.ceil(n / max(len(a), 1))))[:n])]
    mid = (len(a) - n) // 2
    out = [("mid", a[mid:mid + n])]
    for s in range(0, len(a), n):
        seg = a[s:s + n]
        if len(seg) >= 10 * SR:
            out.append((round(s / SR, 1), seg))
    return out


class Mert:
    def __init__(self):
        import torch
        from transformers import AutoModel, Wav2Vec2FeatureExtractor
        self.torch = torch
        self.dev = "mps" if torch.backends.mps.is_available() else "cpu"
        self.m = AutoModel.from_pretrained("m-a-p/MERT-v1-330M", trust_remote_code=True).to(self.dev).eval()
        self.fe = Wav2Vec2FeatureExtractor.from_pretrained("m-a-p/MERT-v1-330M", trust_remote_code=True)

    def __call__(self, seg):
        t = self.torch
        with t.no_grad():
            x = self.fe(seg, sampling_rate=SR, return_tensors="pt")["input_values"].to(self.dev)
            hs = self.m(x, output_hidden_states=True).hidden_states
            h = t.stack([hs[i][0].float() for i in range(6, 19)]).mean(0)
            segs = t.stack([c.mean(0) for c in t.tensor_split(h, K, dim=0)])
        return segs.cpu().numpy().astype(np.float16)


def feats(out, tracks, mert=None, only_mid=False):
    """tracks: [(track, version, wav)]. Writes listen.py's inputs into out/."""
    mert = mert or Mert()
    out = Path(out); out.mkdir(parents=True, exist_ok=True)
    X, rows = [], []
    for track, version, wav in tracks:
        a = mono24(wav)
        for w, seg in windows(a):
            if only_mid and w != "mid":
                continue
            rows.append({"row": len(X), "track": track, "version": version, "window": w,
                         "seconds": round(len(seg) / SR, 2), "duration": round(len(a) / SR, 2), "wav": str(wav)})
            X.append(mert(seg))
    np.save(out / "X_renders.npy", np.stack(X))
    with open(out / "renders.jsonl", "w") as f:
        f.writelines(json.dumps(r) + "\n" for r in rows)
    return np.stack(X), rows


def profile(path):
    """Band shares of spectral power (mono sum), centroid, crest, onset rate, width (side/mid, dB)."""
    a, sr = read(path)
    mid = a.mean(1)
    side = (a[:, 0] - a[:, 1]) / 2 if a.shape[1] > 1 else np.zeros_like(mid)
    n = 8192
    hop = n // 2
    win = np.hanning(n)
    if len(mid) < n:
        mid_p = np.pad(mid, (0, n - len(mid)))
    else:
        mid_p = mid
    frames = np.lib.stride_tricks.sliding_window_view(mid_p, n)[::hop] * win
    P = (np.abs(np.fft.rfft(frames, axis=1)) ** 2).mean(0)
    f = np.fft.rfftfreq(n, 1 / sr)
    tot = P.sum() + 1e-30
    out = {name: float(P[(f >= lo) & (f < hi)].sum() / tot) for name, lo, hi in BANDS}
    out["centroid_hz"] = float((f * P).sum() / tot)
    rms = float(np.sqrt((mid ** 2).mean()) + 1e-12)
    out["crest_db"] = float(20 * np.log10(np.abs(mid).max() / rms + 1e-12))
    out["rms_dbfs"] = float(20 * np.log10(rms))
    out["peak_dbfs"] = float(20 * np.log10(np.abs(a).max() + 1e-12))
    out["width_db"] = float(10 * np.log10(((side ** 2).mean() + 1e-20) / ((mid ** 2).mean() + 1e-20)))
    out["mono"] = bool(out["width_db"] < -80)                    # left and right are the same signal
    if a.shape[1] > 1 and not out["mono"]:
        L, R = a[:, 0].astype(np.float64), a[:, 1].astype(np.float64)
        el, er = (L ** 2).mean(), (R ** 2).mean()
        out["correlation"] = float((L * R).mean() / (np.sqrt(el * er) + 1e-20))
        out["balance_db"] = float(10 * np.log10((er + 1e-20) / (el + 1e-20)))          # above 0: the right is louder
        side_p = np.pad(side, (0, n - len(side))) if len(side) < n else side
        Ps = (np.abs(np.fft.rfft(np.lib.stride_tricks.sliding_window_view(side_p, n)[::hop] * win, axis=1)) ** 2).mean(0)
        for name, lo, hi in (("low", 0, 250), ("mid", 250, 2000), ("high", 2000, 1e9)):      # sides against centre, per band
            sel = (f >= lo) & (f < hi)
            out[f"width_{name}_db"] = (float(10 * np.log10((Ps[sel].sum() + 1e-30) / (P[sel].sum() + 1e-30)))
                                       if P[sel].sum() > 1e-3 * tot else None)
        out["low_correlation"] = None
        if len(L) > 8192:
            from scipy.signal import butter, sosfiltfilt
            sos = butter(4, 120, fs=sr, output="sos")
            l, r = sosfiltfilt(sos, L), sosfiltfilt(sos, R)
            d = np.sqrt((l ** 2).mean() * (r ** 2).mean())
            if d > 1e-12:
                out["low_correlation"] = float((l * r).mean() / d)
    # onsets: positive spectral flux peaks on a 10 ms grid
    h2, n2 = int(sr * 0.010), 1024
    if len(mid) > n2 + h2:
        S = np.abs(np.fft.rfft(np.lib.stride_tricks.sliding_window_view(mid, n2)[::h2] * np.hanning(n2), axis=1))
        flux = np.maximum(np.diff(np.log1p(100 * S), axis=0), 0).sum(1)
        thr = np.median(flux) + 1.5 * flux.std()
        pk = (flux[1:-1] > flux[:-2]) & (flux[1:-1] >= flux[2:]) & (flux[1:-1] > thr)
        idx = np.flatnonzero(pk)
        keep = [i for j, i in enumerate(idx) if j == 0 or i - idx[j - 1] > 5]      # >= 60 ms apart
        out["onsets_per_s"] = round(len(keep) / (len(mid) / sr), 2)
    # comfort-style high-band measures: 4-10 kHz envelope, peak over median (dB); longest steady tone above 3 kHz
    e = hf_envelope(mid, sr)
    med = np.median(e)
    out["hf_transient_db"] = float(20 * np.log10((e.max() + 1e-9) / (med + 1e-9)))
    out["duration_s"] = round(len(mid) / sr, 2)
    return out


def hf_envelope(x, sr, lo=4000, hi=10000, n=1024):
    h = n // 2
    S = np.abs(np.fft.rfft(np.lib.stride_tricks.sliding_window_view(np.pad(x, (0, n)), n)[::h] * np.hanning(n), axis=1))
    f = np.fft.rfftfreq(n, 1 / sr)
    return np.sqrt((S[:, (f >= lo) & (f < hi)] ** 2).mean(1))


class Ears:
    """MERT plus the ears adapter (in numpy): a WAV -> the 32 audio tokens the Zap worker writes into the session."""

    def __init__(self, adapter_dir, mert=True):
        if str(adapter_dir) == "none":                            # no ears: measurements only
            self.w = self.mert = None
            return
        from safetensors.numpy import load_file
        A = Path(adapter_dir)
        self.w = {k: v.astype(np.float32) for k, v in load_file(str(A / "adapter.safetensors")).items()}
        z = np.load(A / "mert_norm.npz")
        self.mu, self.sd = z["mu"].astype(np.float32), z["sd"].astype(np.float32)
        self.mert = Mert() if mert else None

    def tokens(self, feats):                                     # feats [8, 1024] MERT -> [32, H] float32
        from scipy.special import erf
        w = self.w
        x = (feats.astype(np.float32) - self.mu) / self.sd
        z = np.concatenate([x + w["seg_pos"], np.broadcast_to(x.mean(0, keepdims=True), x.shape)], -1)
        z = (z - z.mean(-1, keepdims=True)) / np.sqrt(z.var(-1, keepdims=True) + 1e-5) * w["norm_in.weight"] + w["norm_in.bias"]
        z = z @ w["fc1.weight"].T + w["fc1.bias"]
        z = z * 0.5 * (1 + erf(z / np.sqrt(2)))
        z = (z @ w["fc2.weight"].T + w["fc2.bias"]).reshape(32, -1) + w["tok_pos"]
        z = z / np.sqrt((z * z).mean(-1, keepdims=True) + 1e-6)
        return (z * w["gain"]).astype(np.float32)

    def hear(self, wav, out_npy, sides_npy=None, keep=None):
        """Writes the take's audio tokens; with sides_npy, also the tokens of the sides alone when the take is stereo.
        With keep (a folder), the MERT features themselves are saved there: they outlive any one adapter.
        Without ears (adapter "none") it returns the measurements alone."""
        if self.w is None:
            p = profile(wav)
            p["sides_heard"] = False
            return p
        a = mono24(wav)
        f = self.mert(windows(a)[0][1])
        np.save(out_npy, self.tokens(f).astype(np.float16))
        if keep:
            np.save(Path(keep) / "feats.npy", f)
        p = profile(wav)
        p["sides_heard"] = False
        if sides_npy and not p["mono"] and p["width_db"] > -45 and p["rms_dbfs"] > -70:
            fs = self.mert(windows(side24(wav))[0][1])
            np.save(sides_npy, self.tokens(fs).astype(np.float16))
            if keep:
                np.save(Path(keep) / "feats_side.npy", fs)
            p["sides_heard"] = True
        return p


def serve(adapter_dir):
    """One JSON request per line on stdin ({wav, tokens}); one '@@'-prefixed JSON answer per line on stdout."""
    ears = Ears(adapter_dir)
    print("@@" + json.dumps({"ready": True, "device": ears.mert.dev if ears.mert else "none"}), flush=True)
    for line in sys.stdin:
        try:
            r = json.loads(line)
            print("@@" + json.dumps({"ok": True, "profile": ears.hear(r["wav"], r["tokens"], r.get("sides"), r.get("keep"))}), flush=True)
        except Exception as e:                                   # the driver reports it to the player and carries on
            print("@@" + json.dumps({"ok": False, "error": f"{type(e).__name__}: {e}"}), flush=True)


if __name__ == "__main__":
    if sys.argv[1] == "serve":
        serve(sys.argv[2])
    elif sys.argv[1] == "feats":
        tr = [(t.split("=")[0], "v1", t.split("=", 1)[1]) for t in sys.argv[3:]]
        X, rows = feats(sys.argv[2], tr)
        print("DONE", X.shape)
    else:
        for w in sys.argv[2:]:
            print(json.dumps({"file": w, **profile(w)}))
