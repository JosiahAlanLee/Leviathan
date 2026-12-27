"""Exclusive Digi 003 playback for the Linux SC lane launcher."""
import argparse
import fcntl
import os
from pathlib import Path
import re
import signal
import subprocess as sp
import sys
import tempfile
import time
from contextlib import ExitStack, contextmanager

from audio_cpu import bind_audio_loops

STATUS = Path("/proc/asound/D003Rack/pcm0p/sub0/status")


def configuration(headroom):
    if not 0 <= headroom <= 4096:
        raise ValueError("Headroom must be between 0 and 4096 frames")
    positions = " ".join(f"AUX{i}" for i in range(18))
    return f"""
 {{ factory = adapter args = {{
    factory.name = api.alsa.pcm.sink
    node.name = digi_private
    node.always-process = true
    priority.driver = 30000
    node.force-quantum = 256
    node.description = DigiPrivate
    media.class = Audio/Sink
    api.alsa.path = "hw:D003Rack,0"
    api.alsa.period-size = 256
    api.alsa.period-num = 4
    api.alsa.headroom = {headroom}
    audio.format = S32
    audio.rate = 48000
    audio.channels = 18
    audio.position = [ {positions} ]
    resample.disable = true
    channelmix.disable = true
    adapter.auto-port-config = {{ mode = dsp monitor = false control = false position = preserve }}
 }} }}
"""


def pulse(*args):
    return sp.check_output(["pactl", *args], text=True, timeout=5).strip()


def restore(*args):
    try:
        pulse(*args)
    except (OSError, sp.SubprocessError) as error:
        print("Check desktop routing:", error, file=sys.stderr)


@contextmanager
def parked(sink):
    sinks = [line.split() for line in pulse("list", "short", "sinks").splitlines()]
    ids = [row[0] for row in sinks if row[1] == sink]
    if len(ids) != 1:
        raise RuntimeError(f"Expected one desktop sink named {sink}")
    sid = ids[0]
    streams = [row[0] for row in map(str.split, pulse("list", "short", "sink-inputs").splitlines())
               if row[1] == sid]
    with ExitStack() as stack:
        if streams:
            hold = f"lev_hold_{os.getpid()}"
            module = pulse("load-module", "module-null-sink", f"sink_name={hold}", "rate=48000")
            stack.callback(restore, "unload-module", module)
            for stream in streams:
                pulse("move-sink-input", stream, hold)
                stack.callback(restore, "move-sink-input", stream, sink)
        stack.callback(restore, "suspend-sink", sink, "0")
        pulse("suspend-sink", sink, "1")
        for _ in range(40):
            if "closed" in STATUS.read_text():
                break
            time.sleep(.2)
        else:
            raise RuntimeError("Digi playback still busy")
        yield


@contextmanager
def child(command, env):
    process = sp.Popen(command, env=env)
    try:
        yield process
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except sp.TimeoutExpired:
                process.kill()
                process.wait()


@contextmanager
def dedicated(headroom, left, right, *, driver_cpu=None):
    if left == right or not all(1 <= port <= 8 for port in (left, right)):
        raise ValueError("Choose two distinct line outputs from 1 to 8")
    if driver_cpu is not None and driver_cpu not in os.sched_getaffinity(0):
        raise ValueError(f"CPU {driver_cpu} unavailable for the private Digi driver")
    adapter = configuration(headroom)
    cards = Path("/proc/asound/cards").read_text()
    guid = re.search(r"\[D003Rack\s*\][^\n]*\n[^\n]*GUID ([0-9a-fA-F]{16})", cards)
    if not guid or not STATUS.exists():
        raise RuntimeError("Digi 003 Rack playback device unavailable")
    sink = f"alsa_output.firewire-0x{guid[1].lower()}.multichannel-output"
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    with (runtime / "lev-digi.lock").open("a") as lock, tempfile.TemporaryDirectory() as tmp:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        conf = Path(tmp) / "private.conf"
        original = Path("/usr/share/pipewire/pipewire.conf").read_text()
        marker = "context.objects = ["
        if original.count(marker) != 1:
            raise RuntimeError("Unexpected PipeWire configuration layout")
        conf.write_text(original.replace(marker, marker + adapter))
        env = dict(os.environ, LEV_PRIVATE_SOCKET=f"{tmp}/canvas.sock", PIPEWIRE_RUNTIME_DIR=tmp, PIPEWIRE_REMOTE="pipewire-0",
                   PULSE_SERVER=f"unix:{tmp}/pulse/native", PIPEWIRE_QUANTUM="256/48000",
                   PIPEWIRE_LATENCY="256/48000", LEV_SC_LEFT=f"DigiPrivate:playback_AUX{left-1}",
                   LEV_SC_RIGHT=f"DigiPrivate:playback_AUX{right-1}")
        if driver_cpu is None:
            driver_cpu = env.get("LEV_SC_AUDIO_CPU")
        else:
            # run.py also uses this variable to bind scsynth and Leviathan.
            # Driver-only placement takes precedence for this session.
            env.pop("LEV_SC_AUDIO_CPU", None)
        with parked(sink), child(["pipewire", "-c", str(conf)], env) as server:
            for _ in range(50):
                if server.poll() is not None:
                    raise RuntimeError("Private PipeWire exited during startup")
                if (Path(tmp) / "pipewire-0").exists():
                    ports = sp.run(["pw-jack", "jack_lsp"], env=env, capture_output=True,
                                   text=True, timeout=3).stdout.splitlines()
                    if all(env[key] in ports for key in ("LEV_SC_LEFT", "LEV_SC_RIGHT")):
                        break
                time.sleep(.1)
            else:
                raise RuntimeError("Digi line outputs unavailable")
            bind_audio_loops(driver_cpu, server.pid)
            yield env, server


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--headroom", type=int, default=512, help="extra ALSA frames")
    parser.add_argument("--driver-cpu", type=int, metavar="N",
                        help="pin only the private PipeWire data loop to CPU N, overriding LEV_SC_AUDIO_CPU")
    parser.add_argument("--outputs", type=int, nargs=2, default=(1, 2), metavar=("LEFT", "RIGHT"))
    args = parser.parse_args()
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    signal.signal(signal.SIGHUP, lambda *_: sys.exit(129))
    print("Exclusive Digi playback. Desktop streams will be parked until exit.", flush=True)
    with dedicated(args.headroom, *args.outputs, driver_cpu=args.driver_cpu) as (env, server):
        with child([sys.executable, str(Path(__file__).with_name("run.py"))], env) as app:
            while app.poll() is None:
                if server.poll() is not None:
                    raise RuntimeError("Private PipeWire stopped")
                time.sleep(.2)
            return app.returncode


if __name__ == "__main__":
    sys.exit(main())
