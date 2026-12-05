#[cfg(not(target_os = "android"))]
fn main() -> eframe::Result<()> {
    match leviathan_app::run_cli_main(std::env::args().skip(1)) {
        leviathan_app::CliOutcome::LaunchGui => leviathan_app::run_desktop(),
        leviathan_app::CliOutcome::Exit(0) => Ok(()),
        leviathan_app::CliOutcome::Exit(code) => std::process::exit(code),
    }
}

// cargo-apk runs the NativeActivity entry point in the library, not this binary.
#[cfg(target_os = "android")]
fn main() {}
