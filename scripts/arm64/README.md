# Leviathan desktop for Debian 13 ARM64

This packages the full Linux desktop binary. Use an ordinary account inside
Android Linux Terminal. No root, system installation, kernel changes or network
listener are required. Keep Verified Boot and SELinux enabled. Use the guest's
existing Wayland and Mesa/EGL libraries. Hardware access depends on what the
guest exposes.

## Install

Copy the trusted lev-fit file to Downloads. Verify its SHA-256 against the
build output before running it. The internal archive checksum detects damage
but cannot authenticate a modified script. In Debian run

    sh /mnt/shared/Download/lev-fit

Open Terminal's monitor view. For a dock, maximize Terminal and use the
four-corners icon to refresh its display area. The launcher requests
fullscreen after the guest display size settles and retries once after
1.25 seconds if the guest still reports a window. File → Toggle fullscreen
or F11 switches modes. Leaving fullscreen disables automatic fitting.
In a restored window use File → Window size for 960×600, 1280×720 or
1600×900. Requests are limited by reported monitor space and the compositor
can adjust or decline them. Use
`LEVIATHAN_FULLSCREEN=0 ~/leviathan` to start windowed. Android controls the
outer Terminal window. Use Full resolution if supported. Future
launches use ~/leviathan. Append --install-only to the installer to skip
opening the UI. Run ~/leviathan --check for device diagnostics. If an unrelated
~/leviathan already exists, installation stops. Projects remain separate.
To uninstall, remove only the generated ~/leviathan symlink and versioned
application data under ~/.local/share/leviathan-arm64.

The launcher requests software GL because the initial automatic graphics
launch lost its Wayland connection on the Pixel. This may limit visuals and
raise CPU use. The launcher respects existing LIBGL_ALWAYS_SOFTWARE and
WGPU_BACKEND overrides. The first launch showed /dev/snd/seq missing, so
ALSA sequencer MIDI is unverified. Audio ready means the guest opened a
stream. Verify actual output separately at low volume. A USB DAC attached
to Android might appear only as a virtual sound card inside the guest.

## Build and test

Use the pinned Cargo.lock and matching Rust std (tested with Rust 1.100.0),
clang/lld and llvm-strip (23), pkg-config, GNU coreutils, gzip and tar.
Supply absolute paths without spaces. Extract libasound2-dev, libasound2t64
and libasound2-data from Debian trixie arm64 into the ALSA tree. This build
used alsa-lib 1.2.14-1+deb13u1. The fallback is dynamically loaded only if
the standard library is absent. Debian copyright notices and LGPL are bundled.
Retain corresponding sources and third-party notices before redistribution.

    bash scripts/arm64/build.sh CROSS_SYSROOT ALSA_TREE OUTPUT [RUST_SYSROOT]

The QEMU guest test in guest-test.sh uses the external isolated ARM64 lab.
Supply the installer at /lev-arm64, /test.leviathan.json (examples/drive-seance-demo.leviathan.json),
a writable /tmp/dock-home and /run/user/1000, Phoc, Mesa software rendering,
grim, D-Bus and the unprivileged lab launcher. Mount the script as /dock-session.
The test checks UID, capabilities and NoNewPrivs, rejects a collision and a
truncated installer, exports the catalog, validates the demo, renders PCM16,
and captures a Wayland frame. Inspect the frame and compositor messages in
addition to exit status. The lab has no audio device and runs with no NIC.

## SoundLink round-trip diagnostics

Use Native UDP v3 on loopback port 9477 and enable LINK. The SoundLink
menu shows the count of exact replies and last returned sequence. The
monitor accepts each of the most recent 256 outstanding frames at most
once, only from the selected local endpoint. Replies never change the
synth. A one-way receiver can continue to operate with zero replies.
Disabling LINK clears the counters. For a dedicated test launch, set
`LEVIATHAN_SOUNDLINK_TRACE=1` and capture stderr to a fresh private file.
The app reports the first exact match and every sixteenth match.
