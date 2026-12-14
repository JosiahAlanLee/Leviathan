#!/usr/bin/env python3
"""Independent ByteBus studio relay. Python 3.10+, standard library only."""
import argparse
import json
import os
from pathlib import Path
import secrets
import socket
import struct
import tempfile
import time
from bytebus_lan import Frame, Receiver, endpoint, MAX, PERIOD
from bytebus_control import Health, HealthReceiver, SIZE as HEALTH_SIZE

MAX_NODES = 32
MAX_FILE = 262144

def read_snapshot(path):
    with open(path, "rb") as f:
        data = f.read(MAX_FILE + 1)
    if len(data) > MAX_FILE:
        raise ValueError("Session too large")
    return data

def load(path):
    return json.loads(read_snapshot(path))

def integer(value, lo, hi):
    return type(value) is int and lo <= value <= hi

def validate(data):
    if not isinstance(data, dict) or data.get("version") != 1:
        raise ValueError("Unsupported studio session version")
    if not integer(data.get("revision"), 0, MAX):
        raise ValueError("Invalid revision")
    if not isinstance(data.get("name"), str) or not 1 <= len(data["name"].strip()) <= 128:
        raise ValueError("Invalid session name")
    bind = endpoint(data["bind"])
    nodes = data["nodes"]
    if not isinstance(nodes, list) or not 1 <= len(nodes) <= MAX_NODES:
        raise ValueError("Expected 1–32 nodes")
    by_id, addresses, names = {}, set(), set()
    for n in nodes:
        if not isinstance(n, dict) or not integer(n.get("id"), 1, 65535) or n["id"] in by_id:
            raise ValueError("Invalid/duplicate node ID")
        name = n.get("name")
        if not isinstance(name, str) or not 1 <= len(name.strip()) <= 64 or name.strip() in names:
            raise ValueError("Invalid/duplicate node name")
        addr = endpoint(n["endpoint"])
        if addr == bind or addr in addresses:
            raise ValueError("Duplicate endpoint or relay address")
        if not integer(n.get("tx"), 1, 65535) or not integer(n.get("rx"), 1, 65535):
            raise ValueError("Stream IDs must be 1–65535")
        names.add(name.strip())
        addresses.add(addr)
        by_id[n["id"]] = dict(n, address=addr)
    routes = data["routes"]
    if not isinstance(routes, list) or len(routes) > MAX_NODES:
        raise ValueError("Invalid route count")
    writers = {}
    for r in routes:
        if not isinstance(r, dict) or not integer(r.get("source"), 1, 65535) or not integer(r.get("destination"), 1, 65535):
            raise ValueError("Invalid route")
        src, dst = r["source"], r["destination"]
        if src not in by_id or dst not in by_id or src == dst or dst in writers:
            raise ValueError("Unknown endpoint, self-route or multiple writers")
        if r.get("operation") not in ("identity", "invert", "and", "xor") or not integer(r.get("mask"), 0, 255):
            raise ValueError("Invalid byte operation")
        writers[dst] = r
    return bind, by_id, writers

def atomic_json(path, data):
    path = Path(path)
    fd, temp = tempfile.mkstemp(prefix="."+path.name+".", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            json.dump(data, f, separators=(",", ":"))
            f.flush()
        os.replace(temp, path)
    finally:
        if os.path.exists(temp):
            os.unlink(temp)

def host_pressure(root=Path("/proc/pressure")):
    """Linux kernel PSI avg10 percentages, relay host only; unavailable is null."""
    pressure = {}
    for resource in ("cpu", "memory", "io"):
        try:
            with (root / resource).open("r", encoding="ascii") as f:
                lines = f.read(4096).splitlines()
            line = next(row for row in lines if row.startswith("some "))
            value = float(next(field[6:] for field in line.split() if field.startswith("avg10=")))
            pressure[resource] = value if 0.0 <= value <= 100.0 else None
        except (OSError, ValueError, StopIteration, UnicodeError):
            pressure[resource] = None
    return pressure

class Ingress:
    def __init__(self, node):
        self.node = node
        self.receiver = Receiver(node["tx"])
        self.health = HealthReceiver()
        self.health_rejected = 0
        self.next_health_probe = 0.0
        self.accepted = self.gaps = self.rejected = 0
    def accept(self, frame, now):
        old = self.receiver.last
        if not self.receiver.accept(frame, now):
            self.rejected += 1
            return
        self.accepted += 1
        if old and old.session == frame.session:
            self.gaps += max(0, frame.seq-old.seq-1)

class Egress:
    def __init__(self, node, now):
        self.node = node
        self.session = secrets.randbelow(MAX)+1
        self.start = now
        self.seq = 0
        self.sent = 0
        self.errors = 0
    def frame(self, word, now):
        self.seq += 1
        # This is a new state stream, not a publication/event stream.
        return Frame(word, self.node["rx"], self.session, self.seq, 0,
                     max(0, int((now-self.start)*1e6)))

class Studio:
    def __init__(self, data, now):
        self.bind, _, _ = validate(data)
        self.inputs, self.outputs = {}, {}
        self.writers = {}
        self.revision = -1
        self.name = ""
        self.error = None
        self.apply(data, now)
    def apply(self, data, now):
        bind, nodes, writers = validate(data)
        if bind != self.bind:
            raise ValueError("Relay bind change requires restart")
        if data["revision"] < self.revision:
            raise ValueError("Older revision; save as a newer revision or restart")
        # Preserve receiver high-water marks and destination stream identity
        # when the actual endpoint/stream has not changed.
        inputs, outputs = {}, {}
        for ident, node in nodes.items():
            old = self.inputs.get(ident)
            inputs[ident] = old if old and (old.node["address"], old.node["tx"]) == (node["address"], node["tx"]) else Ingress(node)
            old_out = self.outputs.get(ident)
            outputs[ident] = old_out if old_out and (old_out.node["address"], old_out.node["rx"]) == (node["address"], node["rx"]) else Egress(node, now)
        self.inputs, self.outputs, self.writers = inputs, outputs, writers
        self.by_wire = {(n["address"], n["tx"]): inputs[i] for i,n in nodes.items()}
        self.revision, self.name, self.error = data["revision"], data["name"], None
    def ingest(self, raw, sender, now):
        if raw[:4] == b"BBC1":
            try:
                health = Health.unpack(raw)
            except ValueError:
                return
            target = self.by_wire.get((sender, health.stream))
            if target and not target.health.accept(health, target.receiver, now):
                target.health_rejected += 1
            return
        try:
            frame = Frame.unpack(raw)
        except ValueError:
            return
        target = self.by_wire.get((sender, frame.stream))
        if target:
            target.accept(frame, now)
    def word(self, ident, now):
        route = self.writers.get(ident)
        if not route:
            return None
        value = self.inputs[route["source"]].receiver.word(now)
        if value is None:
            return None
        op, mask = route["operation"], route["mask"]
        if op == "invert":
            return value ^ 255
        if op == "and":
            return value & mask
        if op == "xor":
            return value ^ mask
        return value
    def tick(self, sock, now):
        for ident, output in self.outputs.items():
            wire = output.frame(self.word(ident, now), now).pack()
            try:
                sock.sendto(wire, output.node["address"])
                output.sent += 1
            except OSError:
                output.errors += 1
        # 40-byte probe is safe for legacy peers (they ignore the magic).
        # Only query endpoints with a live BBL1 session. Never forward it.
        for src in self.inputs.values():
            rec = src.receiver
            if rec.last is None or rec.at is None or now-rec.at >= .75 or now < src.next_health_probe:
                continue
            src.next_health_probe = now + 1.0
            probe = struct.pack("<4sBBHQ24x", b"BBQ1", 0, 0, rec.last.stream, rec.last.session)
            try:
                sock.sendto(probe, src.node["address"])
            except OSError:
                pass
    def status(self, now):
        nodes = []
        for ident, src in self.inputs.items():
            rec, out = src.receiver, self.outputs[ident]
            age = None if rec.at is None else max(0, int((now-rec.at)*1000))
            nodes.append(dict(id=ident, word=rec.word(now), age_ms=age,
                              online=age is not None and age < 750,
                              accepted=src.accepted, gaps=src.gaps, rejected=src.rejected,
                              output_word=self.word(ident, now), sent=out.sent, send_errors=out.errors,
                              health=src.health.status(rec, now), health_rejected=src.health_rejected))
        return dict(version=1, revision=self.revision, name=self.name, error=self.error, nodes=nodes)

def run(path, status):
    path, status = Path(path).resolve(), Path(status).resolve()
    if path == status:
        raise ValueError("Session and status paths must differ")
    # The signature must describe exactly the graph we applied. A second
    # read could silently acknowledge a concurrent save without applying it.
    signature = read_snapshot(path)
    studio = Studio(json.loads(signature), time.monotonic())
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind(studio.bind)
        sock.settimeout(.01)
        print("ByteBus Studio control plane at", studio.bind, flush=True)
        next_tick = next_status = next_reload = next_pressure = 0.
        pressure = None
        try:
            while True:
                now = time.monotonic()
                if now >= next_reload:
                    next_reload = now + .25
                    try:
                        current = read_snapshot(path)
                        if current != signature:
                            studio.apply(json.loads(current), now)
                            signature = current
                        else:
                            studio.error = None
                    except (OSError, ValueError, KeyError, TypeError, RecursionError) as exc:
                        studio.error = str(exc)[:240]
                if now >= next_tick:
                    studio.tick(sock, now)
                    next_tick = now + PERIOD
                if now >= next_pressure:
                    next_pressure = now + 1.
                    pressure = host_pressure()
                if now >= next_status:
                    next_status = now + .25
                    try:
                        snapshot = studio.status(now)
                        snapshot["relay_host_pressure_avg10"] = pressure
                        atomic_json(status, snapshot)
                    except OSError as exc:
                        # A status-file failure must not interrupt music.
                        print("Status write failed:", exc, flush=True)
                try:
                    raw, sender = sock.recvfrom(HEALTH_SIZE + 1)
                    studio.ingest(raw, sender, time.monotonic())
                except socket.timeout:
                    pass
        except KeyboardInterrupt:
            for output in studio.outputs.values():
                try:
                    sock.sendto(output.frame(None, time.monotonic()).pack(), output.node["address"])
                except OSError:
                    pass

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("session")
    p.add_argument("--status", help="Status JSON path; default SESSION.status.json")
    args = p.parse_args()
    run(args.session, args.status or args.session+".status.json")

if __name__ == "__main__":
    main()
