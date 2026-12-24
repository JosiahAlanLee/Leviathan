// SPDX-License-Identifier: BSD-3-Clause
//! Finding installed plugins. Reading a plugin's name means running its code,
//! so each file is opened in a child process: one that crashes or hangs is
//! reported and skipped instead of taking the app with it.
use crate::{format_for_path, Info};
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(20);
const WORKERS: usize = 4;
const MAX_DEPTH: usize = 6;
/// Plugins may print while loading, so the child marks its one line of output.
const MARKER: &str = "LEVIATHAN-PLUGINS ";

#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub plugins: Vec<Info>,
    /// Files that could not be read, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

/// The formats' standard search folders for this system.
fn folders() -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = Vec::new();
    for variable in ["CLAP_PATH", "VST3_PATH"] {
        folders.extend(std::env::var_os(variable)
            .map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
            .unwrap_or_default());
    }
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    if cfg!(target_os = "windows") {
        for format in ["CLAP", "VST3"] {
            folders.extend(var("COMMONPROGRAMFILES").map(|p| p.join(format)));
            folders.extend(var("LOCALAPPDATA").map(|p| p.join("Programs/Common").join(format)));
        }
    } else if cfg!(target_os = "macos") {
        for format in ["CLAP", "VST3"] {
            folders.push(PathBuf::from("/Library/Audio/Plug-Ins").join(format));
            folders.extend(var("HOME").map(|p| p.join("Library/Audio/Plug-Ins").join(format)));
        }
    } else {
        folders.extend(var("HOME").map(|p| p.join(".clap")));
        folders.extend(var("HOME").map(|p| p.join(".vst3")));
        folders.push("/usr/lib/clap".into());
        folders.push("/usr/lib/vst3".into());
        folders.push("/usr/local/lib/vst3".into());
    }
    folders.retain(|p| !p.as_os_str().is_empty());
    folders
}

fn collect(folder: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for path in entries.flatten().map(|entry| entry.path()) {
        // A plug-in can be a folder or a single file, so never look inside one.
        if format_for_path(&path).is_some() {
            found.push(path);
        } else if depth < MAX_DEPTH && path.is_dir() {
            collect(&path, depth + 1, found);
        }
    }
}

/// Every installed plugin, without opening any.
pub fn installed() -> Vec<PathBuf> {
    let mut found = files();
    found.extend(units());
    found
}

/// Audio Units, from the system's list and under the file names `au` gives them.
fn units() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    let mut found = crate::au::installed();
    #[cfg(not(target_os = "macos"))]
    let mut found: Vec<PathBuf> = Vec::new();
    found.sort();
    found.dedup();
    found
}

fn files() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for folder in folders() {
        collect(&folder, 0, &mut found);
    }
    found.sort();
    found.dedup();
    found
}

/// Installed files with this name. Projects save the file name, not the
/// folder, so they move between machines and do not reveal the author's paths.
pub fn find(file: &str) -> Vec<PathBuf> {
    let all = if format_for_path(Path::new(file)) == Some(crate::AU) { units() } else { files() };
    all.into_iter().filter(|path| path.file_name() == Some(OsStr::new(file))).collect()
}

/// The child process's whole job: describe one file on stdout.
pub fn child_scan(path: &Path) -> Result<(), String> {
    let plugins = crate::describe(path)?;
    let json = serde_json::to_string(&plugins).map_err(|e| e.to_string())?;
    println!("\n{MARKER}{json}");
    Ok(())
}

fn scan_file(program: &Path, flag: &str, path: &Path) -> Result<Vec<Info>, String> {
    let mut child = Command::new(program)
        .arg(flag)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start the scanner: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("the scanner has no output")?;
    // Read on another thread so a chatty plugin cannot fill the pipe and stall.
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < TIMEOUT => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("did not answer within {} seconds", TIMEOUT.as_secs()));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let bytes = reader.join().map_err(|_| "the scanner's output was lost")?;
    parse(&bytes).unwrap_or_else(|| Err(if status.success() {
        "gave no description".into()
    } else {
        format!("failed to load ({status})")
    }))
}

fn parse(bytes: &[u8]) -> Option<Result<Vec<Info>, String>> {
    let text = String::from_utf8_lossy(bytes);
    let json = text.lines().rev().find_map(|line| line.strip_prefix(MARKER))?;
    Some(serde_json::from_str(json).map_err(|e| e.to_string()))
}

/// Describe every installed plugin. `program flag FILE` must end in
/// [`child_scan`]. Blocks until done, so call it from a background thread.
pub fn scan(program: &Path, flag: &str) -> Scan {
    let files = installed();
    let next = AtomicUsize::new(0);
    let result = Mutex::new(Scan::default());
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(files.len()) {
            scope.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    // The system describes Audio Units without running their code.
                    let outcome = if format_for_path(path) == Some(crate::AU) { crate::describe(path) }
                        else { scan_file(program, flag, path) };
                    let mut result = result.lock().unwrap_or_else(|e| e.into_inner());
                    match outcome {
                        Ok(plugins) => result.plugins.extend(plugins),
                        Err(reason) => result.failed.push((path.clone(), reason)),
                    }
                }
            });
        }
    });
    let mut result = result.into_inner().unwrap_or_else(|e| e.into_inner());
    result.plugins.sort_by_key(|p| (p.name.to_lowercase(), p.path.clone()));
    result.failed.sort();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn description_survives_a_plugin_that_prints() {
        let info = Info { id: "a.b".into(), name: "B".into(), vendor: String::new(), format: crate::CLAP.into(), path: "/x/b.clap".into(), effect: true, instrument: false };
        let json = serde_json::to_string(&[&info]).unwrap();
        let output = format!("hello from a plugin\n{MARKER}{json}\nbye");
        assert_eq!(parse(output.as_bytes()), Some(Ok(vec![info])));
        assert_eq!(parse(b"only noise"), None);
    }

    #[test]
    fn extensions_select_their_format() {
        assert_eq!(format_for_path(Path::new("a.clap")), Some(crate::CLAP));
        assert_eq!(format_for_path(Path::new("a.VST3")), Some(crate::VST3));
        assert_eq!(format_for_path(Path::new("a.dll")), None);
        assert_eq!(format_for_path(Path::new("aumu dls  appl.audiounit")), Some(crate::AU));
        assert_eq!(format_for_path(Path::new("folder/aumu dls  appl.audiounit")), None);
    }
}
