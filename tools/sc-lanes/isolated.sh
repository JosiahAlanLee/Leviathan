#!/bin/bash
set -eu
cd "$(dirname "$0")"
export XDG_RUNTIME_DIR="$(mktemp -d)" XDG_CONFIG_HOME="$PWD/test-config" XDG_STATE_HOME="$PWD/test-state"
export PIPEWIRE_RUNTIME_DIR="$XDG_RUNTIME_DIR" PULSE_SERVER="unix:$XDG_RUNTIME_DIR/pulse/native"
mkdir -p "$XDG_CONFIG_HOME/wireplumber/main.lua.d"
sed '/monitor.enable()/d' /usr/share/wireplumber/main.lua.d/90-enable-all.lua > "$XDG_CONFIG_HOME/wireplumber/main.lua.d/90-enable-all.lua"
pipewire >pw.log 2>&1 & p=$!
trap 'kill ${q:-} $p ${w:-} ${u:-} 2>/dev/null || true' EXIT
sleep .35
if [ -n "${LEV_SC_AUDIO_CPU:-}" ]; then
    python3 -c 'import sys; from audio_cpu import bind_audio_loops; bind_audio_loops(*map(int, sys.argv[1:]))' "$LEV_SC_AUDIO_CPU" "$p"
fi
wireplumber -c main.conf >wp.log 2>&1 & w=$!
wireplumber -c policy.conf >policy.log 2>&1 & q=$!
pipewire-pulse >pulse.log 2>&1 & u=$!
sleep 1
pactl list short sinks |tee sinks.log
if grep -v auto_null sinks.log |grep -q .;then exit 1;fi
pw-jack jack_lsp |tee ports.log
if grep -qi 'Digi\|alsa' ports.log;then exit 1;fi
xvfb-run -a python3 -u run.py "$1" >"$1.log" 2>&1 || { tail -16 "$1.log";exit 1; }
tail -8 "$1.log"
kill $q || true
