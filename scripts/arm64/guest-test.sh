#!/bin/sh
set -eu
export HOME=/tmp/dock-home LANG=C.UTF-8 XDG_RUNTIME_DIR=/run/user/1000
export WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_HEADLESS_OUTPUTS=1 WLR_LIBINPUT_NO_DEVICES=1
export XDG_SESSION_TYPE=wayland GSETTINGS_BACKEND=memory WAYLAND_DISPLAY=wayland-0
if [ "$#" = 0 ]; then exec dbus-run-session -- /dock-session test; fi
cd "$HOME"
test "$(id -u)" = 1000
grep -Eq '^CapEff:[[:space:]]+0+$' /proc/self/status
grep -Eq '^NoNewPrivs:[[:space:]]+1$' /proc/self/status
echo LEV-USER
echo keep >leviathan
if sh /lev-arm64 --install-only; then exit 1; fi
grep -q keep leviathan
mv leviathan old
head -c 3000 /lev-arm64 >truncated
if sh truncated --install-only; then exit 1; fi
sh /lev-arm64 --install-only
./leviathan --catalog --compact >catalog
wc -c catalog
./leviathan --validate /test.leviathan.json
./leviathan --render-wav /test.leviathan.json test.wav --loops 1 --tail 0 --rate 44100 --pcm16
wc -c test.wav
test "$(wc -c <test.wav)" -gt 10000
echo LEV-WAV
printf '[core]\nxwayland=false\n[output:HEADLESS-1]\nmode = 1280x800\nscale = 1\n' >phoc.ini
phoc -C "$PWD/phoc.ini" >phoc.log 2>&1 &
comp=$!
trap 'tail -30 phoc.log; tail -35 gui.log' EXIT
for i in $(seq 1 25); do test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" && break; sleep 1; done
export LP_NUM_THREADS=3
./leviathan >gui.log 2>&1 &
app=$!
for i in $(seq 1 18); do
    sleep 5
    kill -0 "$app"
    grim -o HEADLESS-1 capture.png
    wc -c capture.png
    if [ "$(wc -c <capture.png)" -gt 30000 ]; then break; fi
done
test "$(wc -c <capture.png)" -gt 30000
echo BEGIN-LEV
base64 capture.png
echo END-LEV
wlr-randr --output HEADLESS-1 --custom-mode 1382x731
sleep 9
kill -0 "$app"
grim -o HEADLESS-1 docked.png
echo BEGIN-DOCKED
base64 docked.png
echo END-DOCKED
kill "$app" "$comp"
wait "$app" || true
wait "$comp" || true
echo LEV-DONE
