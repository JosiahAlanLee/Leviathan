"""Live SuperCollider launch settings shared by the lane runner and soak tests."""
from pathlib import Path
import re

def server_command(port):
    # Delay buffers and long, overlapping releases exhaust the small default RT pool.
    return ('source sc-env.sh; export SC_JACK_DEFAULT_INPUTS="" SC_JACK_DEFAULT_OUTPUTS=""; '
            f'exec pw-jack "$sc/bin/scsynth" -u {int(port)} -B 127.0.0.1 '
            '-i 0 -o 16 -m 65536 -z 64 -D 0 -R 0 -U "$sc/lib/SuperCollider/plugins"')

def preset_names():
    source = Path(__file__).with_name("presets.scd").read_text()
    return re.findall(r"^SynthDef\(\\(\w+),", source, re.MULTILINE)


def connect_ports(source, target):
    """Allow fresh JACK clients a short window to see newly registered ports."""
    import subprocess
    import time

    for attempt in range(6):
        result = subprocess.run(
            ["pw-jack", "jack_connect", source, target],
            capture_output=True, text=True, timeout=3,
        )
        if result.returncode == 0:
            return
        detail = result.stdout + result.stderr
        if "not a valid port" not in detail or attempt == 5:
            raise RuntimeError(f"Cannot connect {source} to {target}: {detail.strip()}")
        time.sleep(0.05)
