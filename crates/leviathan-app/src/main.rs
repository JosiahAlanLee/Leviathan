#[cfg(not(target_os = "android"))]
fn main() -> eframe::Result<()> {
    match leviathan_app::try_run_cli(std::env::args().skip(1)) {
        Ok(true) => Ok(()),
        Ok(false) => leviathan_app::run_desktop(),
        Err(message) => {
            eprintln!("leviathan-app: {message}");
            std::process::exit(2);
        }
    }
}

// cargo-apk runs the NativeActivity entry point in the library, not this binary.
#[cfg(target_os = "android")]
fn main() {}
