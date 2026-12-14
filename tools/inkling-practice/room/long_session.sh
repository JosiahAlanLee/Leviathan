#!/bin/zsh
# Practise for MINUTES in all. When a session ends early (the driver closed an overgrown or stuck conversation, the
# player went quiet, or an error), start the next one. After an error the next one starts a new conversation from the
# notebook; three errors running end the run. `touch room/STOP_ALL` ends it after the current session writes its notes.
#   ../queue/gpu_turn.sh zsh long_session.sh 180
cd "${0:A:h}" || exit 1
rm -f room/STOP_ALL
END=$(( $(date +%s) + $1 * 60 ))
fails=0; n=0; fresh=()
while (( $(date +%s) < END - 120 && fails < 3 )); do
  rem=$(( (END - $(date +%s)) / 60 ))
  echo "[long] session of $rem min starting at $(date +%H:%M) $fresh"
  python3 practice.py --minutes $rem $fresh
  rc=$?
  n=$(( n + 1 ))
  if [[ -e room/STOP_ALL ]]; then rm -f room/STOP_ALL; echo "[long] STOP_ALL seen"; break; fi
  if (( rc != 0 )); then
    fails=$(( fails + 1 )); fresh=(--fresh)
    echo "[long] the driver exited with $rc; the next session starts a new conversation"; sleep 20
  else
    fails=0; fresh=()
  fi
done
echo "[long] finished at $(date +%H:%M) after $n session(s), $fails error(s) at the end"
