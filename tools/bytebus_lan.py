#!/usr/bin/env python3
"""ByteBus LAN v1 reference codec, explicit relay, test sender/monitor."""
import argparse
import ipaddress
import json
import secrets
import socket
import struct
import time
from dataclasses import dataclass

WIRE = struct.Struct("<4sBBHQQQQ")
MAX = (1 << 63) - 1
LEASE = .75
PERIOD = .04

def endpoint(text):
    if not isinstance(text, str):
        raise ValueError("Expected IPv4:port string")
    host, sep, port = text.rpartition(":")
    ip = ipaddress.IPv4Address(host)
    if not any(ip in ipaddress.IPv4Network(net) for net in
               ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "127.0.0.0/8", "169.254.0.0/16")):
        raise ValueError("Private IPv4/loopback/link-local address required")
    if not sep or not 1 <= int(port) <= 65535:
        raise ValueError("Invalid port")
    return str(ip), int(port)

@dataclass(frozen=True)
class Frame:
    word: int | None
    stream: int
    session: int
    seq: int
    publications: int
    micros: int

    def pack(self):
        if not 1 <= self.stream <= 65535 or not 1 <= self.session <= MAX or not 1 <= self.seq <= MAX:
            raise ValueError("Invalid stream/session/sequence")
        if not 0 <= self.publications <= MAX or not 0 <= self.micros <= MAX:
            raise ValueError("Invalid counter")
        if self.word is not None and not 0 <= self.word <= 255:
            raise ValueError("Invalid word")
        return WIRE.pack(b"BBL1", int(self.word is not None), self.word or 0,
                         self.stream, self.session, self.seq, self.publications, self.micros)

    @staticmethod
    def unpack(data):
        if len(data) != WIRE.size:
            raise ValueError("Invalid size")
        magic, flag, word, stream, session, seq, publications, micros = WIRE.unpack(data)
        if magic != b"BBL1" or flag not in (0, 1) or (flag == 0 and word != 0):
            raise ValueError("Invalid header")
        frame = Frame(word if flag else None, stream, session, seq, publications, micros)
        frame.pack()
        return frame

class Receiver:
    def __init__(self, stream):
        self.stream = stream
        self.last = None
        self.at = None
        self.retired = set()

    def accept(self, frame, now):
        if frame.stream != self.stream:
            return False
        if self.last:
            if frame.session == self.last.session:
                if (frame.seq <= self.last.seq or frame.publications < self.last.publications
                        or frame.micros < self.last.micros):
                    return False
            else:
                if now - self.at < LEASE or frame.session in self.retired:
                    return False
                self.retired.add(self.last.session)
                if len(self.retired) > 64:
                    self.retired.pop()
        self.last, self.at = frame, now
        return True

    def word(self, now):
        return self.last.word if self.last and now - self.at < LEASE else None

def route_table(config):
    bind = endpoint(config["bind"])
    routes = {}
    writers = set()
    for row in config["routes"]:
        source, stream = endpoint(row["from"]), int(row["stream"])
        destinations = [endpoint(x) for x in row["to"]]
        key = source, stream
        if not 1 <= stream <= 65535 or key in routes or source == bind or not destinations:
            raise ValueError("Invalid/duplicate route")
        for dst in destinations:
            if dst in (source, bind) or (dst, stream) in writers:
                raise ValueError("Self-route or ambiguous writer")
            writers.add((dst, stream))
        routes[key] = destinations
    return bind, routes

def relay(config):
    bind, routes = route_table(config)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind(bind)
        print("ByteBus relay listening at", bind, flush=True)
        while True:
            data, sender = sock.recvfrom(41)
            try:
                frame = Frame.unpack(data)
            except ValueError:
                continue
            for dst in routes.get((sender, frame.stream), ()):
                sock.sendto(data, dst)

def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest="mode", required=True)
    r = sub.add_parser("relay")
    r.add_argument("config")
    for mode in ("send", "monitor"):
        q = sub.add_parser(mode)
        q.add_argument("--bind", required=True)
        q.add_argument("--peer", required=True)
        q.add_argument("--stream", type=int, required=True)
        if mode == "send":
            q.add_argument("--word", type=lambda v: int(v, 0), default=0)
            q.add_argument("--ramp", action="store_true")
    args = p.parse_args()
    if args.mode == "relay":
        with open(args.config, encoding="utf-8") as f:
            relay(json.load(f))
        return
    peer, bind = endpoint(args.peer), endpoint(args.bind)
    if peer == bind or not 1 <= args.stream <= 65535:
        p.error("Peer must differ from bind; stream 1..65535")
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind(bind)
        sock.settimeout(.1)
        if args.mode == "send":
            session = secrets.randbelow(MAX) + 1
            start = time.monotonic()
            seq = 0
            try:
                while True:
                    seq += 1
                    word = ((args.word + seq - 1) & 255) if args.ramp else args.word
                    sock.sendto(Frame(word, args.stream, session, seq, 0,
                                      int((time.monotonic()-start)*1e6)).pack(), peer)
                    time.sleep(PERIOD)
            except KeyboardInterrupt:
                sock.sendto(Frame(None, args.stream, session, seq+1, 0,
                                  int((time.monotonic()-start)*1e6)).pack(), peer)
        else:
            rx = Receiver(args.stream)
            previous = object()
            try:
                while True:
                    try:
                        data, src = sock.recvfrom(41)
                        if src == peer:
                            rx.accept(Frame.unpack(data), time.monotonic())
                    except (socket.timeout, ValueError):
                        pass
                    value = rx.word(time.monotonic())
                    if value != previous:
                        print("disconnected" if value is None else f"0x{value:02X} ({value})", flush=True)
                        previous = value
            except KeyboardInterrupt:
                pass

if __name__ == "__main__":
    main()
