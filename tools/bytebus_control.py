"""BBC1 management telemetry; distinct from BBL1 musical state."""
from dataclasses import dataclass
import struct

WIRE = struct.Struct("<4sBBHQQQQQQII")
SIZE = WIRE.size
MAX = (1 << 63) - 1
UNKNOWN64 = (1 << 64) - 1
UNKNOWN32 = (1 << 32) - 1
LEASE = 3.0
KINDS = {1: "Leviathan", 2: "Gorgon", 3: "Leviathan Droid"}

@dataclass(frozen=True)
class Health:
    kind: int
    flags: int
    stream: int
    session: int
    seq: int
    micros: int
    received: int
    callbacks: int
    misses: int
    xruns: int
    load_p99: int

    @classmethod
    def unpack(cls, raw):
        if len(raw) != SIZE:
            raise ValueError("Invalid BBC1 length")
        magic, *fields = WIRE.unpack(raw)
        f = cls(*fields)
        if (magic != b"BBC1" or f.kind not in KINDS or f.flags & ~3
                or not f.stream or not 1 <= f.session <= MAX
                or not 1 <= f.seq <= MAX or f.micros > MAX or f.received > MAX
                or any(v > MAX and v != UNKNOWN64 for v in (f.callbacks, f.misses))
                or (f.load_p99 > 4000 and f.load_p99 != UNKNOWN32)):
            raise ValueError("Invalid BBC1 fields")
        return f

    def pack(self):
        return WIRE.pack(b"BBC1", self.kind, self.flags, self.stream,
                         self.session, self.seq, self.micros, self.received,
                         self.callbacks, self.misses, self.xruns, self.load_p99)

class HealthReceiver:
    """Use BBL1's accepted session identity; never update BBL1 lease/state."""
    def __init__(self):
        self.last = None
        self.at = None

    def accept(self, frame, state, now):
        if state.last is None or state.at is None or now - state.at >= .75:
            return False
        if frame.session != state.last.session or frame.stream != state.last.stream:
            return False
        if self.last and self.last.session == frame.session:
            if (frame.kind != self.last.kind or frame.seq <= self.last.seq
                    or frame.micros < self.last.micros or frame.received < self.last.received):
                return False
        self.last, self.at = frame, now
        return True

    def status(self, state, now):
        f = self.last
        if f is None or state.last is None or state.last.session != f.session:
            return None
        def optional(v, sentinel):
            return None if v == sentinel else v
        return dict(client=KINDS[f.kind], age_ms=max(0, int((now-self.at)*1000)),
                    online=now-self.at < LEASE, receive_selected=bool(f.flags & 1),
                    remote_valid=bool(f.flags & 2), received=f.received,
                    uptime_ms=f.micros//1000,
                    callbacks=optional(f.callbacks, UNKNOWN64),
                    deadline_misses=optional(f.misses, UNKNOWN64),
                    xruns=optional(f.xruns, UNKNOWN32),
                    load_p99_permille=optional(f.load_p99, UNKNOWN32))
