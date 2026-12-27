#!/bin/sh
# Linux, Rack 2 SDK. Use a private link even if a live session is running.
set -eu
cd "$(dirname "$0")"
sdk=${RACK_DIR:-../../../Rack-SDK}
tmp=$(mktemp -d)
trap 'rm -f "$tmp/session" "$tmp/test.link"; rmdir "$tmp"' EXIT
"${CXX:-c++}" -std=c++17 -O2 -I"$sdk/include" -I"$sdk/dep/include" session.cpp \
    -L"$sdk" -Wl,-rpath,"$sdk" -lRack -o "$tmp/session"
LEVIATHAN_RACK_LINK="$tmp/test.link" "$tmp/session"
