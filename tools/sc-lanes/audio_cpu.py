"""Optional placement of local PipeWire audio threads before connecting JACK ports."""

import os
from pathlib import Path


def bind_audio_loops(cpu, *pids):
    """Only pass processes owned by this launch. Never target a desktop server."""
    if cpu is None:
        return
    cpu = int(cpu)
    threads = []
    for pid in pids:
        matches = []
        for task in Path("/proc", str(pid), "task").iterdir():
            try:
                if (task / "comm").read_text().strip() == "pw-data-loop":
                    matches.append(int(task.name))
            except FileNotFoundError:
                continue  # A worker exited during enumeration.
        if len(matches) != 1:
            raise RuntimeError(f"Expected one PipeWire data loop in {pid}, got {matches}")
        tid = matches[0]
        if cpu not in os.sched_getaffinity(tid):
            raise ValueError(f"CPU {cpu} unavailable for thread {tid}")
        threads.append(tid)
    for tid in threads:
        os.sched_setaffinity(tid, {cpu})
    print(f"PipeWire data loops {threads} on CPU {cpu}", flush=True)
