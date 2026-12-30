#!/bin/bash
# SPDX-License-Identifier: BSD-3-Clause
# Rust std for aarch64-unknown-linux-gnu, clang/lld, llvm-strip and pkg-config.
set -euo pipefail
root=$(realpath "${1:?Debian GNU ARM64 cross sysroot}")
sdk=$(realpath "${2:?Debian ARM64 ALSA development and runtime packages extracted together}")
out=$(realpath -m "${3:?output file}")
std=$(realpath "${4:-$(rustc --print sysroot)}")
cd "$(dirname "$0")/../.."
export PKG_CONFIG_SYSROOT_DIR_aarch64_unknown_linux_gnu=$sdk
export PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu=$sdk/usr/lib/aarch64-linux-gnu/pkgconfig
export CC_aarch64_unknown_linux_gnu=clang
export CFLAGS_aarch64_unknown_linux_gnu="--target=aarch64-linux-gnu --sysroot=$root"
export AR_aarch64_unknown_linux_gnu=llvm-ar
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=clang
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="--sysroot=$std -Clink-arg=--target=aarch64-linux-gnu -Clink-arg=--sysroot=$root -Clink-arg=--gcc-toolchain=$root/usr -Clink-arg=-fuse-ld=lld -Clink-arg=-Wl,-z,relro,-z,now -Lnative=$sdk/usr/lib/aarch64-linux-gnu"
cargo build --locked --release --target aarch64-unknown-linux-gnu -p leviathan-app --bin leviathan-app
bash scripts/arm64/pack.sh "${CARGO_TARGET_DIR:-target}/aarch64-unknown-linux-gnu/release/leviathan-app" "$sdk" "$out"
