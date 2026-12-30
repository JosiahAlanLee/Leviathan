#!/bin/bash
# SPDX-License-Identifier: BSD-3-Clause
set -euo pipefail
bin=$(realpath "${1:?ARM64 release binary}")
sdk=$(realpath "${2:?Debian ARM64 ALSA sysroot}")
out=$(realpath -m "${3:?installer destination}")
readelf -h "$bin" | grep -q 'Machine:.*AArch64'
cd "$(dirname "$0")"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/app/lib"
llvm-strip --strip-debug -o "$stage/app/leviathan-app" "$bin"
chmod 755 "$stage/app/leviathan-app"
install -m755 launch "$stage/app/launch"
cp ../../LICENSE "$stage/app/"
cp -L "$sdk/usr/lib/aarch64-linux-gnu/libasound.so.2" "$stage/app/lib/"
cp -r "$sdk/usr/share/alsa" "$stage/app/"
for pkg in libasound2t64 libasound2-data; do
    cp "$sdk/usr/share/doc/$pkg/copyright" "$stage/app/$pkg.copyright"
done
cp /usr/share/common-licenses/LGPL-2.1 "$stage/app/"
(cd "$stage/app"
find . -type f ! -name files.sha256 -print0 | LC_ALL=C sort -z | xargs -0 sha256sum >files.sha256
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -cf - . | gzip -n >../archive)
digest=$(sha256sum "$stage/archive" | cut -d' ' -f1)
sed "s/@SHA@/$digest/" install.in >"$out"
cat "$stage/archive" >>"$out"
sha256sum "$out"
