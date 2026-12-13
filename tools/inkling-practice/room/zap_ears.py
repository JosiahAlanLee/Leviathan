#!/usr/bin/env python3
"""Zap worker with ears: the same private Zap service, plus audio tokens written into the session's own context.

Run it the way zap/launch.sh runs zap.service, through the Zap runtime's interpreter:

    EARS_SPOOL=/path/to/takes bash zap/study/performance.sh /path/to/zap_ears.py --runtime "$INKLING_RUNTIME" ...

How it hears. Text that reaches the model may contain a take: 32 consecutive " sound" tokens followed (within a few
tokens) by the label "take NNNN" or "sides NNNN". If EARS_SPOOL/take-NNNN.npy (or sides-NNNN.npy) exists ([32, H] float32, the ears adapter's output for
that take's MERT features), those 32 positions get the audio tokens as their input embeddings instead of the
" sound" embedding. Everything else is Zap's own code path: the tokens are committed to the live cache like any
others, so the block can be kept or zapped like any other block. Without a spool file the text is left as text.

Nothing in the Zap checkout is edited: this module replaces Native.prefill in its own process only.
"""
import os
import re
import sys
from pathlib import Path

import mlx.core as mx
import numpy as np

import zap.native as zn

N_TOK = 32
SPOOL = Path(os.environ.get("EARS_SPOOL", str(Path(__file__).resolve().parent / "room" / "spool")))
_orig_prefill = zn.Native.prefill
_ph = {}


def _placeholder(engine):
    if id(engine) not in _ph:
        ids = engine.tokenizer.encode(" sound", add_special_tokens=False)
        if len(ids) != 1:
            raise RuntimeError(f"the ears placeholder is not one token: {ids}")
        _ph[id(engine)] = ids[0]
    return _ph[id(engine)]


def find_takes(engine, tokens):
    """{index in tokens: audio vector} for every registered take found in this token run."""
    ph = _placeholder(engine)
    over, i, n = {}, 0, len(tokens)
    while i < n:
        if tokens[i] != ph:
            i += 1
            continue
        j = i
        while j < n and tokens[j] == ph:
            j += 1
        if j - i >= N_TOK:
            # the label follows the sound ("... (take 0007)" or "... (sides 0007)"); older text put it in front
            m = re.findall(r"\b(take|sides) (\d+)", engine.tokenizer.decode(tokens[j:j + 24]), re.I)[:1]
            if not m:
                m = re.findall(r"\b(take|sides) (\d+)", engine.tokenizer.decode(tokens[max(0, i - 24):i]), re.I)[-1:]
            path = SPOOL / f"{m[0][0].lower()}-{int(m[0][1]):04d}.npy" if m else None
            if path is not None and path.is_file():
                a = np.load(path).astype(np.float32)
                if a.shape[0] == N_TOK:
                    for k in range(N_TOK):
                        over[i + k] = a[k]
                    print(f"[ears] {m[0][0].lower()} {int(m[0][1]):04d} heard at token {i}", flush=True)
        i = j
    return over


def prefill(self, state, tokens, cancelled=lambda: False):
    if not tokens:
        return state
    over = find_takes(self, tokens)
    if not over:
        return _orig_prefill(self, state, tokens, cancelled)
    inner = self.model.model
    with mx.stream(self.stream):
        uid = -1
        start = self.length(state.cache)
        row = self._bind(uid, start, state.history)
        try:
            for i in range(0, len(tokens), 512):
                if cancelled():
                    raise zn.Cancelled()
                chunk = tokens[i:i + 512]
                hit = [j for j in range(i, i + len(chunk)) if j in over]
                if not hit:
                    self._capture(state.cache, uid, chunk)
                    continue
                ids = mx.array([chunk], dtype=mx.uint32)
                E = inner.embed_norm(inner.embed(ids))
                rows = mx.array(np.stack([over[j] for j in hit])).astype(E.dtype)
                E[0, mx.array([j - i for j in hit])] = rows
                capture = dict.fromkeys(self.drafter.target_layer_ids)
                hidden = inner(ids, state.cache, E, capture)
                self.drafter.seed(uid, list(capture.values()))
                mx.eval(hidden, [state.cache[key].state for key, _ in self.layout if key is not None])
            end = start + len(tokens)
            if self.length(state.cache) != end:
                raise RuntimeError("prefill did not commit its full suffix")
            return zn.NativeState(state.cache, self._history(row, end))
        finally:
            self.drafter.release([uid])


zn.Native.prefill = prefill

if __name__ == "__main__":
    from zap.service import main
    sys.exit(main())
