# Install Leviathan from source

Leviathan 0.1.0 has no prebuilt downloads yet. You build the desktop app from
source using Cargo, the build tool included with Rust. Set aside space for the
build and for the projects and WAVs you make.

Main is developed for Linux and macOS first. [CI](../.github/workflows/ci.yml)
builds and tests on Ubuntu, macOS and Windows. The Linux release build and
private audio startup were checked for this guide. The macOS and Windows
install and launch steps are untested here. For the experimental Android tablet
build, see [Android preview](ANDROID_PREVIEW.md).

## 1. Install the tools

### Ubuntu or Debian

Open Terminal. Install Git, curl and the compiler tools, then install the audio
and windowing packages from CI.

```bash
sudo apt-get update
sudo apt-get install -y git curl build-essential
sudo apt-get install -y \
  pkg-config \
  libasound2-dev \
  libxcb-render0-dev \
  libxcb-shape0-dev \
  libxcb-xfixes0-dev \
  libxkbcommon-dev \
  libssl-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
```

Accept the default stable toolchain in the [Rust installer](https://rust-lang.org/tools/install/).
The last line makes Cargo available in this terminal.

### macOS

Open Terminal and run:

```bash
xcode-select --install
```

Complete the Command Line Tools installer. It provides Git and the system
linker. If macOS says the tools are already installed, continue with Rust.

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
```

Accept the default stable toolchain in the [Rust installer](https://rust-lang.org/tools/install/).

### Windows

Open PowerShell and run:

```powershell
winget install --exact --id Git.Git
winget install --exact --id Rustlang.Rustup
```

Use the stable MSVC toolchain. Accept the C++ build tools if the Rust installer
offers to install them. If you set up Visual Studio Build Tools separately,
select **Desktop development with C++** and include a Windows SDK. Open a new
PowerShell window after the installers finish. [Rust setup on Windows](https://learn.microsoft.com/en-us/windows/dev-environment/rust/setup)
· [MSVC prerequisites](https://rust-lang.github.io/rustup/installation/windows-msvc.html)

On any of the three platforms, check that the terminal can see both tools.

```text
git --version
cargo --version
```

Each command should print a version number.

## 2. Get the code

The following commands put the source in a `Leviathan` folder in your home directory.
Use Terminal on Linux or macOS, or PowerShell on Windows.

```text
cd "$HOME"
git clone https://github.com/JosiahAlanLee/Leviathan.git
cd Leviathan
```

Git prints the clone progress. Your terminal is now in the folder containing
`Cargo.toml`, the Rust workspace manifest.

## 3. Build

From the `Leviathan` folder, compile a release build.

```text
cargo build --release -p leviathan-app
```

Cargo fetches dependencies as needed and prints lines beginning with
`Compiling`. A successful build ends with `Finished` and puts the app under
`target/release/`. One Linux workstation with a Ryzen 5 5600X built commit
`1c7ed6e` in 54.74 seconds from an empty target directory with dependencies
already cached. The target directory occupied 790 MiB. Your first build may
also spend time downloading dependencies.

## 4. Run and check audio

Stay in the `Leviathan` folder. Launch the binary you just built.

**Linux and macOS**

```bash
./target/release/leviathan-app
```

**Windows PowerShell**

```powershell
.\target\release\leviathan-app.exe
```

1. Look for the tracker window and the green **Audio ready** indicator.
2. Turn your output volume down. Press <kbd>Ctrl</kbd>+<kbd>O</kbd> on Linux or
   Windows, or <kbd>Cmd</kbd>+<kbd>O</kbd> on macOS. Enter
   `examples/first-session.leviathan.json` and click **Open Project**.
3. Click **Play**. A green row should move in the grid and the stereo meter
   beside the tempo should respond. Raise your output volume gradually to
   confirm you can hear playback through your selected system output. Click
   **Pause** when you are done.

Follow the [first-session guide](GETTING_STARTED.md) to edit and export the project.

## 5. Update later

Close Leviathan and run these commands from your checkout.

```text
git switch main
git pull --ff-only
cargo build --release -p leviathan-app
```

Git prints `Already up to date.` or lists incoming changes. Wait for Cargo
to print `Finished`, then launch the binary again as in step 4.

## 6. Remove

Close the app and move any saved projects or exports you want to keep out
of the checkout. If you only want to reclaim build space, run `cargo clean`
from the checkout. Cargo removes the generated target files.

To remove the entire checkout installed by step 2, use the command for your
platform. This deletes the source, build and any files you left in that folder.

**Linux and macOS**

```bash
cd "$HOME"
rm -r -- "$HOME/Leviathan"
```

**Windows PowerShell**

```powershell
Set-Location $HOME
Remove-Item -LiteralPath "$HOME\Leviathan" -Recurse
```

The `Leviathan` folder disappears. Rust and Git remain available to other projects.

## Troubleshooting

- **Build cannot find ALSA on Linux.** The ALSA dependency may report
  `Pkg-config failed - usually this is because alsa development headers are not installed.`
  Install `pkg-config` and `libasound2-dev` using the Ubuntu or Debian
  commands above, then run the build again.
- **The app has no output device.** The app can show **Audio unavailable**
  with the detail `Offline UI clock (no audio device)`. Connect or enable
  an output, select it as your system default, then close and reopen Leviathan.
- **The window cannot start its GPU renderer.** The windowing backend can report
  `Failed to create wgpu adapter, no suitable adapter found:` followed by details.
  Launch in a desktop session with a working graphics driver. If you are
  remote, try launching from the machine's desktop session.
