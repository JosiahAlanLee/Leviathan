#!/bin/zsh
# Run a command with the GPU to itself: hold the Inkling queue, wait for any running job, unload Inkling from oMLX,
# take a shared lock file, run the command, then always release the queue.
#   gpu_turn.sh COMMAND [ARGS...]
# Other GPU work (renders, other models) can take the same lock ($INKLING_GPU_LOCK) to stay out of the way.
set -u
Q=${INKLING_QUEUE_DIR:-${0:A:h}/state}
OMLX=${OMLX_URL:-http://127.0.0.1:11434}
MODEL=${INKLING_MODEL:-Inkling-2-Mini-oQ4e-mtp}
held_by_us=0
release() { [[ $held_by_us == 1 ]] && rm -f $Q/PAUSE && echo "[gpu_turn] queue released"; }
trap release EXIT INT TERM

mkdir -p $Q
if [[ ! -e $Q/PAUSE ]]; then touch $Q/PAUSE; held_by_us=1; echo "[gpu_turn] queue held"; fi
while pgrep -f "run_job.py" >/dev/null; do echo "[gpu_turn] waiting for the running Inkling job"; sleep 30; done
curl -s -X POST $OMLX/v1/models/$MODEL/unload >/dev/null
for i in {1..30}; do
  loaded=$(curl -s $OMLX/v1/models/status | python3 -c "import json,sys;print(any(m.get('loaded') or m.get('is_loading') for m in json.load(sys.stdin)['models']))" 2>/dev/null)
  [[ $loaded == False ]] && break; sleep 2
done
[[ ${loaded:-} == False ]] || { echo "[gpu_turn] Inkling did not unload; not starting"; exit 4; }
echo "[gpu_turn] Inkling unloaded; GPU free"
/usr/bin/python3 -I -c '
import fcntl, os, subprocess, sys
from pathlib import Path
path = Path(os.environ.get("INKLING_GPU_LOCK", str(Path.home() / ".cache" / "inkling-gpu.lock")))
path.parent.mkdir(parents=True, exist_ok=True)
lock = open(path, "a")
try:
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    print("[gpu_turn] other GPU work holds the lock; not starting"); sys.exit(5)
print("[gpu_turn] GPU lock held", flush=True)
sys.exit(subprocess.call(sys.argv[1:]))
' "$@"
