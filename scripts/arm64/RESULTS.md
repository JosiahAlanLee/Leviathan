# ARM64 workstation test record

Branch `codex/pixel9-arm64-desktop` starts from 5a1d770. The release uses
the desktop application, including the plugin host, DSP, tracker and GPU
crates. The build targets aarch64-unknown-linux-gnu with PIE, immediate
binding and RELRO. No desktop project formats were changed.

The QEMU-tested lev-fit installer SHA-256 is
`8a5b1583a9000bb435301057c4422bab3b9e00ac0dfbd4317621b4a3794b024a`.
The Pixel-tested lev-full installer SHA-256 is
`52697a82eb308acedc7a4bba3fed0dbb17ab6b9ca0acaf4b65f1933b724b2d89`.

## Isolated QEMU

- ARM64 ACK kernel configuration matched the lab baseline. MTE was enabled
  on the virt machine. No network adapter was configured. Boot hardening,
  X.509 and signed/unsigned test input checks passed.
- UID 1000, zero effective capabilities and NoNewPrivs checked. Both the
  unrelated launcher collision and truncated payload were rejected.
- Catalog output was 119048 bytes. Project validation reported three
  existing lane configuration warnings. Offline WAV export produced
  705644 bytes at 44100 Hz, stereo PCM16. No QEMU playback device.
- Full tracker rendered under software GL. The running app survived
  a change from 1280×800 to 1382×731. Both captures show the grid and
  inspector. Two Phoc/wlroots CRITICAL messages about configuring an
  uninitialized xdg_surface remain at startup. The guest powered down
  with PHONE-END-0.

## Pixel 9 Pro, Android 17 Linux Terminal

- Installed in the unprivileged Debian guest. Android reported green
  Verified Boot, locked bootloader and SELinux Enforcing. No policy
  changes, root access or replacement kernel. USB debugging was already
  enabled. Transfer hash matched.
- VirtIO sound, a playback PCM and a graphics render node were present.
  The first automatic renderer lost the connection. Software GL launched
  and showed Audio ready. ALSA sequencer /dev/snd/seq was absent.
- On the first windowed build the user confirmed playback through the
  BZINK DAC with the VT350 dock and LG monitor. Latency, dropouts and
  direct USB passthrough were not measured.
- The fullscreen revision added File → Toggle fullscreen and F11.
  On the docked Pixel, lev-full played audio but opened in a smaller
  window. The user confirmed File → Toggle fullscreen filled the LG.
  On lev-fit the user confirmed BZINK audio and manual fullscreen.
  Automatic fullscreen and window resizing still failed on the dock.
  This installer uses the stock Terminal guest without PineNet hooks.
  The isolated QEMU kernel includes PineNet with pair mode disabled.
  Neither test demonstrates Leviathan traffic over PineNet.

- In portrait, deferred sizing filled the normal viewer but the immersive
  transition still left a strip of wallpaper and the Wayland connection
  subsequently broke. Save before transitions. Dock first and set the
  viewer size before launching. For a windowed fallback run
  `LEVIATHAN_FULLSCREEN=0 ~/leviathan`.
