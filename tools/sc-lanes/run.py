#!/usr/bin/env python3
import os, sys, json, time, struct, socket, subprocess as sp, signal, threading, math, contextlib
from bisect import bisect_right
from pathlib import Path

base = Path(__file__).resolve().parent
os.chdir(base)
setup = base.parent / "canvas-setup"
project = (
    Path(os.environ["LEV_SC_PROJECT"]).resolve()
    if "LEV_SC_PROJECT" in os.environ
    else setup / "auditions" / "Return Current - SC Mixer.leviathan.json"
)
mode = sys.argv[1] if len(sys.argv) > 1 else "mixer"
probe = mode == "probe"
cal = mode != "mixer"
if cal:
    assert not any(
        "Digi" in x or "alsa" in x.lower()
        for x in sp.check_output(["pw-jack", "jack_lsp"], text=True).splitlines()
    )
if cal and not os.environ.get("PIPEWIRE_RUNTIME_DIR", "").startswith("/tmp/tmp."):
    raise RuntimeError("Use isolated.sh")
runtime = (
    os.environ["XDG_RUNTIME_DIR"] + "/rc-mixer" + ("-test" if cal else "") + ".sock"
)
osc = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
osc.bind(("127.0.0.1", 0))
port = osc.getsockname()[1]
osc.close()
osc = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
osc.settimeout(3)
events = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
events.bind(("127.0.0.1", 0))
events.settimeout(0.004)


def string(s):
    b = s.encode() + b"\0"
    return b + b"\0" * (-len(b) % 4)


def send(path, *args):
    tags = ","
    data = b""
    for a in args:
        if isinstance(a, str):
            tags += "s"
            data += string(a)
        elif isinstance(a, int):
            tags += "i"
            data += struct.pack(">i", a)
        else:
            tags += "f"
            data += struct.pack(">f", a)
    msg = string(path) + string(tags) + data
    osc.sendto(msg, ("127.0.0.1", port))


def canvas(command, board_id="sc", **kw):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(10 if command == "board_apply" else 1.5)
        s.connect(runtime)
        s.sendall(
            json.dumps(
                dict(
                    protocol=1,
                    session="leviathan",
                    request=dict(command=command, board=board_id, **kw),
                )
            ).encode()
            + b"\n"
        )
        reply = json.loads(s.makefile().readline())
        if not reply["ok"]:
            raise RuntimeError(reply)
        return reply["result"]


state = dict(
    double=False,
    active=True,
    lane="6",
    replace=mode in ("take", "compare"),
    color=35,
    decay=55,
    air=20,
    gain=6,
    depth=0,
    rate=0.35,
)
snapshot = base / ("offline-" + mode + ".json") if cal else Path(os.environ["XDG_RUNTIME_DIR"]) / f"lev-sc-{os.getpid()}.json"
if not cal and "LEV_SC_STATE" in os.environ:
    snapshot = Path(os.environ["LEV_SC_STATE"]).resolve()
    if snapshot.parent != base:
        raise ValueError("Keep the snapshot beside the SynthDef")
state_lock = threading.Lock()
keys = ("color", "decay", "air", "gain", "depth", "rate")
motion = []
state.update(record_motion=mode == "motion", play_motion=False)
if mode == "motion":
    state["replace"] = True
saved = None
if not cal:
    saved = json.loads(project.read_text()).get("instruments", {}).get("supercollider")
    if saved:
        voice = saved["def"]
        if not voice.isascii() or not voice.replace("_", "a").isalnum():
            raise ValueError("Invalid project SynthDef name")
        os.environ["LEV_SC_DEF"] = voice
    elif "LEV_SC_STATE" in os.environ and snapshot.is_file():
        saved = json.loads(snapshot.read_text())
if saved:
    state.update({k: saved[k] for k in state if k in saved})
    motion = saved.get("motion", [])
    state["record_motion"] = False
defaults = dict(
    double=False,
    active=True,
    lane="6",
    replace=False,
    color=35,
    decay=55,
    air=20,
    gain=6,
    depth=0,
    rate=0.35,
)


def publish(values):
    # Publish the entire control state, never a partial slider update.
    tmp = snapshot.with_suffix(".tmp")
    tmp.write_text(
        json.dumps(
            {
                **values,
                "motion": motion,
                "record_motion": False,
                "def": os.environ.get("LEV_SC_DEF", "rcMix"),
            }
        )
    )
    tmp.replace(snapshot)


def item(id, kind, **kw):
    return dict(id=id, content=dict(kind=kind, **kw))


def slider(id, label, m, step=1):
    return item(id, "slider", value=id, label=label, min=0, max=m, step=step)


def board():
    env = dict(
        os.environ,
        CANVAS_SOCKET=runtime,
        CANVAS_SESSION="leviathan",
        XDG_DATA_HOME=str(base / ("test-data" if cal else "mix-data")),
        XDG_STATE_HOME=str(
            Path(os.environ["XDG_RUNTIME_DIR"]) / "state" if cal else base / "mix-state"
        ),
    )
    sp.run([setup / "xy/canvas", "start"], env=env, check=True, stdout=sp.DEVNULL)
    canvas(
        "board_apply",
        title="Return Current   /   SC Mixer",
        transient=True,
        reset_state=True,
        show=True,
        state=state,
        items=[
            item(
                "title",
                "markdown",
                markdown="## Return Current    /    SC Mixer\n**X**   FM colour        **Y**   release length",
            ),
            item(
                "pad",
                "slider",
                value="color",
                y_value="decay",
                min=0,
                max=100,
                step=0.1,
            ),
            item(
                "record_motion",
                "toggle",
                value="record_motion",
                label="Record motion (replace take on play)",
            ),
            item("play_motion", "toggle", value="play_motion", label="Play motion"),
            item(
                "active", "toggle", value="active", label="Play through Leviathan mixer"
            ),
            item("double", "toggle", value="double", label="Also layer CHRD (7)"),
            item(
                "replace",
                "toggle",
                value="replace",
                label="Replace native voices on selected lanes",
            ),
            item(
                "lane",
                "choice",
                value="lane",
                label="Tracker lane",
                options=[
                    dict(
                        value=str(i),
                        label=str(i) + {6: "   PRISM", 7: "   CHRD"}.get(i, ""),
                    )
                    for i in range(1, 9)
                ],
            ),
            slider("air", "Stereo spread", 100),
            slider("gain", "Return level", 12, 0.1),
            slider("depth", "Colour LFO depth", 100),
            slider("rate", "LFO frequency in Hz", 4, 0.01),
            dict(
                item("stop", "button", label="Panic / return to native"),
                do=[dict(set=dict(active=False))],
            ),
            dict(item("reset", "button", label="Reset bell"), do=[dict(set=defaults)]),
        ],
    )


def poll():
    global state
    while True:
        try:
            with state_lock:
                updated = canvas("state_get")["state"]
                if updated != state:
                    state = updated
        except Exception as e:
            print("Canvas disconnected", e)
            state = dict(state, active=False, record_motion=False)
            return
        time.sleep(0.024)


def kill(p):
    if p.poll() is None:
        p.terminate()
        try:
            p.wait(2)
        except sp.TimeoutExpired:
            p.kill()
            p.wait()


def run(stack):
    global state, motion
    if cal:
        id = sp.check_output(
            [
                "pactl",
                "load-module",
                "module-null-sink",
                "sink_name=lev_sc_cal",
                "rate=48000",
                "channels=2",
                "sink_properties=device.description=LevSCCal",
            ],
            text=True,
        ).strip()
        stack.callback(sp.run, ["pactl", "unload-module", id])
    log = open(mode + "-server.log", "w")
    server = sp.Popen(
        [
            "bash",
            "-c",
            'source sc-env.sh; export SC_JACK_DEFAULT_INPUTS="" SC_JACK_DEFAULT_OUTPUTS=""; exec pw-jack "$sc/bin/scsynth" -u '
            + str(port)
            + ' -B 127.0.0.1 -i 0 -o 16 -z 64 -D 0 -R 0 -U "$sc/lib/SuperCollider/plugins"',
        ],
        stdout=log,
        stderr=sp.STDOUT,
    )
    stack.callback(kill, server)
    for _ in range(120):
        text = Path(log.name).read_text()
        if "server ready" in text:
            break
        time.sleep(0.05)
    else:
        raise RuntimeError(text)
    print(text)
    client = text.split("client name is '")[1].split("'")[0]
    name = "rcTick" if probe else os.getenv("LEV_SC_DEF", "rcMix")
    send("/d_load", str(base / (name + ".scsyndef")))
    ack = osc.recv(4096)
    if not ack.startswith(b"/done"):
        raise RuntimeError(ack)
    for i in range(8):
        send("/g_new", 100 + i, 0, 0)
    if not probe:
        publish(state)
        board()
        threading.Thread(target=poll, daemon=True).start()
    env = dict(
        os.environ,
        LEV_SC_ROOT=str(base / "root/usr"),
        LEV_SC_DEF_DIR=str(base),
        LEVIATHAN_CANVAS="1",
        CANVAS_SOCKET=runtime,
        RETURN_CURRENT_XY=os.getenv("RETURN_CURRENT_XY", "1"),
        LEV_SC_STATE=str(snapshot),
        LEV_SC_PORT=str(events.getsockname()[1]),
        LEVIATHAN_CANVAS_PROJECT=str(project),
        CLAP_PATH=str(setup / "effects"),
    )
    if cal:
        env.update(PULSE_SINK="lev_sc_cal", LEV_SC_AUTOPLAY="1")
        if mode in ("compare", "motion"):
            env["LEV_SC_SYNC"] = str(Path(os.environ["XDG_RUNTIME_DIR"]) / "sync")
        if probe:
            env["LEV_SC_PROBE"] = "1"
        if mode == "motion":
            env["LEV_SC_SAVE_TEST"] = "1"
        if mode in ("take", "compare", "motion"):
            env["LEV_SC_CAPTURE"] = "1"
        rec = sp.Popen(
            [
                "parec",
                "--raw",
                "--format=float32le",
                "--rate=48000",
                "--channels=2",
                "-d",
                "lev_sc_cal.monitor",
            ],
            stdout=open(mode + ".raw", "wb"),
        )
        stack.callback(kill, rec)
    app = sp.Popen(
        ["pw-jack", base / "Leviathan-Auto"],
        env=env,
        cwd=project.parent,
        stdout=open(mode + "-app.log", "w"),
        stderr=sp.STDOUT,
    )
    stack.callback(kill, app)
    for _ in range(120):
        if "LevReturn:mix_2" in sp.check_output(["pw-jack", "jack_lsp"], text=True):
            break
        if app.poll() != None:
            raise RuntimeError("Leviathan closed during init")
        time.sleep(0.05)
    else:
        raise RuntimeError("No JACK return ports")
    for i in range(1, 17):
        sp.run(
            [
                "pw-jack",
                "jack_connect",
                client + ":out_" + str(i),
                "LevReturn:sc_" + str(i),
            ],
            check=True,
        )
    outputs = (
        ["LevSCCal:playback_FL", "LevSCCal:playback_FR"]
        if cal
        else [
            os.getenv("LEV_SC_LEFT", "Digi 003 Rack Multichannel:playback_AUX0"),
            os.getenv("LEV_SC_RIGHT", "Digi 003 Rack Multichannel:playback_AUX1"),
        ]
    )
    for i, target in enumerate(outputs):
        sp.run(
            ["pw-jack", "jack_connect", "LevReturn:mix_" + str(i + 1), target],
            check=True,
        )
    begin = time.monotonic()
    last = begin
    old = ()
    node = 1000
    held = {}
    notes = 0
    loaded = False
    step = 0
    oldlane = 0
    watched = False
    verify = None
    verified = False

    def panic():
        send("/clearSched")
        for i in range(8):
            send("/g_freeAll", 100 + i)
        held.clear()

    beat = seconds = 0.0
    rolling = False
    take = []
    published = state

    def perform_sweep():
        # Canvas requests can take longer than a JACK quantum. Never wait
        # for a test gesture on the event loop that handles OSC notes.
        index = 0
        while index <= 100 and app.poll() is None:
            current = beat
            if not rolling or current < 3 + index * 0.12:
                time.sleep(.005)
                continue
            index = min(100, int((current - 3) / .12))
            x = index / 100
            canvas("state_set", board_id=f"rack-{app.pid}",
                   values=dict(record=index < 100, cutoff=100-90*x, drive=90*x))
            canvas("state_set", values=dict(color=90*x, decay=90-75*x, air=80*x, gain=3+4*x)
                   if index < 100 else dict(record_motion=False))
            index += 1

    if mode == "motion":
        threading.Thread(target=perform_sweep, daemon=True).start()
    while app.poll() is None and server.poll() is None:
        now = time.monotonic()
        t = now - begin
        if cal and t > float(os.getenv("DURATION", "14")):
            break
        if cal and t > 3 and not watched:
            watched = True
            Path(mode + "-ports.txt").write_bytes(
                sp.check_output(["pw-jack", "jack_lsp", "-c"])
            )
        if mode == "song" and step < 4 and t > [4, 8, 10, 12][step]:
            canvas(
                "state_set",
                values=[
                    dict(color=84, decay=85, depth=12, double=True),
                    dict(lane="7", replace=True, double=False),
                    dict(active=False),
                    dict(active=True, lane="6", replace=False),
                ][step],
            )
            step += 1
        s = state
        if take and (
            not rolling
            or not s["record_motion"]
            or not s["active"]
            or beat < take[-1][0]
        ):
            motion, take = take, []
            with state_lock:
                state = s = dict(state, record_motion=False, play_motion=True)
                try:
                    canvas(
                        "state_set", values=dict(record_motion=False, play_motion=True)
                    )
                except (OSError, ValueError, RuntimeError):
                    state = s = dict(s, active=False)
            publish(s)
            published = s
            print("Saved Canvas points", len(motion))
            if mode == "motion":
                (Path(os.environ["XDG_RUNTIME_DIR"]) / "motion.ready").touch()
        if rolling and s["record_motion"] and s["active"]:
            values = [s[key] for key in keys]
            if not take or take[-1][1:] != values:
                if take and beat == take[-1][0]:
                    take.pop()
                take.append([beat, *values])
        elif not probe and s != published:
            publish(s)
            published = s
        if motion and s["play_motion"] and not s["record_motion"]:
            point = motion[max(0, bisect_right(motion, [beat, math.inf]) - 1)]
            s = dict(s, **dict(zip(keys, point[1:])))
        lane = (
            int(s["lane"]) - 1
            if s["active"] and not probe and now - last < 0.55
            else -1
        )
        mask = (1 << lane) | (64 if s["double"] else 0) if lane >= 0 else 0
        if mask != oldlane:
            panic()
            oldlane = mask
            old = ()
            print("lane", lane + 1, t)
        amp = float(s["gain"]) / 100
        params = (
            "color",
            min(
                1,
                max(
                    0,
                    (s["color"] + s["depth"] * math.sin(seconds * math.tau * s["rate"]))
                    / 100,
                ),
            ),
            "decay",
            s["decay"] / 100,
            "air",
            s["air"] / 100,
            "level",
            amp / 0.06,
        )
        if lane >= 0 and params != old:
            for j in range(8):
                if mask & (1 << j):
                    send("/n_set", 100 + j, *params)
            if not old:
                print("controls", params)
            old = params
        if verify and now > verify[0]:
            deadline, vid, expected = verify
            send("/s_get", vid, "color")
            osc.settimeout(0.1)
            reply = osc.recv(1024)
            if not reply.startswith(b"/n_set"):
                raise RuntimeError(reply)
            actual = struct.unpack(">f", reply[-4:])[0]
            print("SC readback", vid, actual)
            if expected is None:
                canvas("state_set", values=dict(color=71))
                verify = (now + 0.085, vid, 0.71)
            else:
                assert abs(actual - expected) < 0.001
                verified = True
                verify = None
        try:
            data, addr = events.recvfrom(512)
        except socket.timeout:
            continue
        if data == b"hello":
            last = now
            if (
                mode in ("compare", "motion")
                and mask
                and t > 0.3
                and not Path(env["LEV_SC_SYNC"]).exists()
            ):
                Path(env["LEV_SC_SYNC"]).touch()
            events.sendto(struct.pack(">H", mask * 257 if s["replace"] else mask), addr)
            continue
        k, i, f, v, at, offset = map(float, data.split())
        i = int(i)
        if k == 5:
            rolling, beat, seconds = bool(i), f, v
            continue
        if k in (2, 3):
            panic()
            if k == 3:
                if loaded and not probe:
                    rolling = False
                    canvas(
                        "state_set",
                        values=dict(
                            active=False, record_motion=False, play_motion=False
                        ),
                    )
                loaded = True
        elif k == 4 and probe:
            node += 1
            send("/s_new", name, node, 0, 100, "offset", offset)
            notes += 1
        elif mask & (1 << i):
            if i in held:
                send("/n_set", held.pop(i), "gate", 0.0)
            if k == 1:
                node += 1
                held[i] = node
                notes += 1
                send(
                    "/s_new",
                    name,
                    node,
                    0,
                    100 + i,
                    "out",
                    2 * i,
                    "offset",
                    offset,
                    "freq",
                    f,
                    "amp",
                    v * 0.21,
                    *params,
                )
                if (
                    cal
                    and mode not in ("compare", "motion")
                    and not verified
                    and verify is None
                    and 0.25 < t < 3
                ):
                    verify = (now + 0.09, node, None)
                if notes < 24:
                    print("note", i + 1, f, v, params)
    print("notes", notes, "app", app.poll(), "server", server.poll())
    panic()
    if take:
        motion = take
        publish(dict(state, play_motion=True))
    if mode == "motion":
        assert len(motion) > 20 and state["play_motion"]
        saved = (Path(os.environ["XDG_RUNTIME_DIR"]) / "motion.leviathan.json").read_bytes()
        instruments = json.loads(saved)["instruments"]
        assert len(instruments["supercollider"]["motion"]) == len(motion)
        for node in (3,4):
            p = next(p for p in instruments["patch_studio"]["plugins"] if p["node"] == node)
            print("CLAP points", node, len(p.get("motion", [])))
            assert len(p["motion"]) > 10
        # Keep relative media paths valid when copying out of the test runtime.
        target = project.with_name(f"{project.stem}-motion-{app.pid}.json")
        target.write_bytes(saved)
        print("Saved project", target)
        Path("motion.pcm").write_bytes(
            (Path(os.environ["XDG_RUNTIME_DIR"]) / "lane6.pcm").read_bytes()
        )
    if mode in ("take", "compare"):
        Path("matched.pcm" if mode == "compare" else "lane6.pcm").write_bytes(
            (Path(os.environ["XDG_RUNTIME_DIR"]) / "lane6.pcm").read_bytes()
        )
    if app.poll() not in (None, 0) or server.poll() != None:
        raise RuntimeError("See app and server logs")


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    with contextlib.ExitStack() as stack:
        if not cal and "LEV_SC_STATE" not in os.environ:
            stack.callback(snapshot.unlink, missing_ok=True)
        run(stack)
