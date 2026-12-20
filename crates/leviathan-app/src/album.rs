// SPDX-License-Identifier: BSD-3-Clause
//! An album folder that collects rendered WAVs and hands them to the Imprint
//! command-line program for a reviewed, public release. Leviathan carries no
//! network code: sign-in and upload happen in the separate `imprint` process.
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc::{self, Receiver},
};
use std::thread::{self, JoinHandle};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const ALBUM: &str = "album.json";
const TRACKS: &str = "tracks";

/// The text of an album as typed. `tags` is comma separated and `cover` is a
/// path anywhere on disk; both are put in Imprint's form when a release is staged.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Album {
    pub title: String,
    pub artist: String,
    pub tags: String,
    pub cover: String,
    pub notes: String,
    pub tracks: Vec<Track>,
}

/// One queued render. `file` names a WAV inside the album's `tracks` folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    pub file: String,
    pub title: String,
    pub description: String,
}

/// A numbered release folder laid out for Imprint.
#[derive(Clone, Debug, PartialEq)]
pub struct Staged {
    pub masters: PathBuf,
    pub meta: PathBuf,
    pub plan: PathBuf,
}

static NEXT_STAGING: AtomicU64 = AtomicU64::new(0);

/// Remove an incomplete staging directory unless it was promoted successfully.
struct StagingGuard {
    path: PathBuf,
    armed: bool,
}

impl StagingGuard {
    fn new(folder: &Path) -> io::Result<Self> {
        for _ in 0..100 {
            let id = NEXT_STAGING.fetch_add(1, Ordering::Relaxed);
            let path = folder.join(format!(".release-staging-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path, armed: true }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a unique album staging directory",
        ))
    }

    fn persist(mut self, destination: &Path) -> io::Result<()> {
        if destination.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("release directory already exists: {}", destination.display()),
            ));
        }
        fs::rename(&self.path, destination)?;
        self.armed = false;
        Ok(())
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn copy_is_safe_after_hard_link(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::CrossesDevices | io::ErrorKind::Unsupported
    )
}

fn hard_link_or_copy(from: &Path, to: &Path) -> io::Result<()> {
    let error = match fs::hard_link(from, to) {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    if !copy_is_safe_after_hard_link(&error) {
        return Err(io::Error::new(
            error.kind(),
            format!(
                "could not hard-link {} to {}: {error}",
                from.display(),
                to.display()
            ),
        ));
    }
    fs::copy(from, to).map(|_| ()).map_err(|copy_error| {
        io::Error::new(
            copy_error.kind(),
            format!(
                "could not hard-link {} to {} ({error}); copy also failed: {copy_error}",
                from.display(),
                to.display()
            ),
        )
    })
}

impl Album {
    /// Open an album folder, creating it when it is new.
    pub fn open(folder: &Path) -> io::Result<Self> {
        fs::create_dir_all(folder.join(TRACKS))?;
        match fs::read(folder.join(ALBUM)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        let temp = folder.join("album.json.tmp");
        fs::write(&temp, serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        fs::rename(temp, folder.join(ALBUM))
    }

    /// Copy a rendered WAV into the album, so a later export to the same path
    /// cannot change a queued track.
    pub fn add(&mut self, folder: &Path, wav: &Path) -> io::Result<()> {
        if !wav.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("wav")) || !wav.is_file() {
            return Err(invalid("Choose a rendered .wav file"));
        }
        let stem = wav.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let mut name = format!("{stem}.wav");
        let mut copy = 2;
        while folder.join(TRACKS).join(&name).exists() {
            name = format!("{stem}-{copy}.wav");
            copy += 1;
        }
        fs::copy(wav, folder.join(TRACKS).join(&name))?;
        self.tracks.push(Track { file: name, title: stem, description: String::new() });
        self.save(folder)
    }

    /// What still has to be filled in before a preview, if anything.
    pub fn problem(&self) -> Option<&'static str> {
        if self.title.trim().is_empty() {
            Some("Give the album a title.")
        } else if self.artist.trim().is_empty() {
            Some("Give the album an artist.")
        } else if self.tracks.is_empty() {
            Some("Add at least one rendered WAV.")
        } else if self.tracks.iter().any(|track| track.title.trim().is_empty()) {
            Some("Give every track a title.")
        } else {
            None
        }
    }

    /// Imprint's `--meta` file. Track text is keyed by the staged filename;
    /// empty optional fields are left out.
    fn meta(&self, cover: Option<&str>) -> Value {
        let tracks: Vec<Value> = self
            .tracks
            .iter()
            .enumerate()
            .map(|(index, track)| {
                let mut entry = json!({
                    "file": format!("{:03}.wav", index + 1),
                    "title": track.title.trim(),
                });
                if !track.description.trim().is_empty() {
                    entry["description"] = json!(track.description.trim());
                }
                entry
            })
            .collect();
        let mut meta = json!({
            "title": self.title.trim(),
            "artist": self.artist.trim(),
            "tracks": tracks,
        });
        if !self.notes.trim().is_empty() {
            meta["notes"] = json!(self.notes.trim());
        }
        let tags: Vec<&str> = self.tags.split(',').map(str::trim).filter(|tag| !tag.is_empty()).collect();
        if !tags.is_empty() {
            meta["tags"] = json!(tags);
        }
        if let Some(cover) = cover {
            meta["cover"] = json!(cover);
        }
        meta
    }

    /// Lay out the next free `release-NN` folder: masters numbered in play
    /// order, the cover, and the text for Imprint to import with them. Build
    /// everything in a temporary directory so a failed preview leaves no
    /// partial release behind and does not consume a release number.
    pub fn stage(&self, folder: &Path) -> io::Result<Staged> {
        if let Some(problem) = self.problem() {
            return Err(invalid(problem));
        }
        for track in &self.tracks {
            if Path::new(&track.file).file_name() != Some(OsStr::new(&track.file)) {
                return Err(invalid(format!("Track file name is not plain: {}", track.file)));
            }
        }
        let cover_name = match self.cover.trim() {
            "" => None,
            path => {
                let extension = Path::new(path)
                    .extension()
                    .and_then(OsStr::to_str)
                    .map(str::to_ascii_lowercase)
                    .filter(|ext| matches!(ext.as_str(), "png" | "jpg" | "jpeg"))
                    .ok_or_else(|| invalid("Cover must be a PNG or JPEG file"))?;
                Some(format!("cover.{extension}"))
            }
        };

        let staging = StagingGuard::new(folder)?;
        let staged_masters = staging.path.join("masters");
        fs::create_dir(&staged_masters)?;
        for (index, track) in self.tracks.iter().enumerate() {
            let from = folder.join(TRACKS).join(&track.file);
            // Imprint imports in file-name order.
            let to = staged_masters.join(format!("{:03}.wav", index + 1));
            hard_link_or_copy(&from, &to)?;
        }
        if let Some(name) = &cover_name {
            fs::copy(self.cover.trim(), staged_masters.join(name))?;
        }
        let staged_meta = staging.path.join("meta.json");
        fs::write(
            &staged_meta,
            serde_json::to_vec_pretty(&self.meta(cover_name.as_deref())).map_err(io::Error::other)?,
        )?;

        let root = (1..1000)
            .map(|number| folder.join(format!("release-{number:02}")))
            .find(|path| !path.exists())
            .ok_or_else(|| invalid("This album folder already holds 999 releases"))?;
        staging.persist(&root)?;
        Ok(Staged {
            masters: root.join("masters"),
            meta: root.join("meta.json"),
            plan: root.join("plan"),
        })
    }
}

/// One line from Imprint: a JSON event, or plain text such as the sign-in address.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Event(Value),
    Text(String),
}

fn parse(line: &str) -> Option<Line> {
    let line = line.trim_end();
    if line.is_empty() {
        return None;
    }
    Some(match serde_json::from_str::<Value>(line) {
        Ok(event) if event.get("event").is_some() => Line::Event(event),
        _ => Line::Text(line.to_string()),
    })
}

/// `imprint` on the search path, or the program named by `LEVIATHAN_IMPRINT`.
pub fn program() -> OsString {
    std::env::var_os("LEVIATHAN_IMPRINT").unwrap_or_else(|| "imprint".into())
}

/// Whether the program is an Imprint that reports events and takes `--meta`.
pub fn available(program: &OsStr) -> bool {
    Command::new(program).arg("--help").stdin(Stdio::null()).output().is_ok_and(|output| {
        let help = String::from_utf8_lossy(&output.stdout);
        help.contains("--json") && help.contains("--meta")
    })
}

/// Imprint commands running one after another on a worker thread.
pub struct Job {
    lines: Receiver<Line>,
    worker: JoinHandle<io::Result<()>>,
}

impl Job {
    fn start(program: OsString, commands: Vec<Vec<OsString>>) -> io::Result<Self> {
        let (sender, lines) = mpsc::channel();
        let worker = thread::Builder::new().name("leviathan-imprint".into()).spawn(move || {
            for arguments in commands {
                let mut child = Command::new(&program)
                    .arg("--json")
                    .args(arguments)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .spawn()?;
                let output = child.stdout.take().ok_or_else(|| io::Error::other("Imprint output unavailable"))?;
                for line in BufReader::new(output).lines() {
                    if let Some(line) = parse(&line?) {
                        let _ = sender.send(line);
                    }
                }
                if !child.wait()?.success() {
                    return Err(io::Error::other("Imprint stopped with an error"));
                }
            }
            Ok(())
        })?;
        Ok(Self { lines, worker })
    }

    /// Import the staged masters and build the offline preview. Nothing is uploaded.
    pub fn preview(program: OsString, staged: &Staged, did: &str) -> io::Result<Self> {
        Self::start(
            program,
            vec![
                vec!["import".into(), staged.masters.clone().into(), "--meta".into(), staged.meta.clone().into()],
                vec!["plan".into(), staged.masters.clone().into(), did.trim().into(), staged.plan.clone().into()],
            ],
        )
    }

    /// Publish a reviewed plan. Imprint refuses a digest that does not match it.
    pub fn publish(program: OsString, plan: &Path, sha256: &str) -> io::Result<Self> {
        Self::start(program, vec![vec!["publish".into(), plan.into(), "--public".into(), sha256.into()]])
    }

    pub fn drain(&self) -> impl Iterator<Item = Line> + '_ {
        self.lines.try_iter()
    }

    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn finish(self) -> io::Result<()> {
        self.worker.join().map_err(|_| io::Error::other("Imprint worker stopped unexpectedly"))?
    }
}

/// A plan Imprint has built and not yet published.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    pub plan: PathBuf,
    pub sha256: String,
    pub album: String,
    /// Title, artist and whole seconds of each track, in order.
    pub tracks: Vec<(String, String, u64)>,
}

impl Preview {
    fn read(event: &Value) -> Option<Self> {
        let publication = &event["publication"];
        let tracks = publication["tracks"]
            .as_array()?
            .iter()
            .map(|track| Some((track["title"].as_str()?.to_string(), track["artist"].as_str()?.to_string(), track["duration"].as_u64()?)))
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            plan: PathBuf::from(event["plan"].as_str()?),
            sha256: event["sha256"].as_str()?.to_string(),
            album: publication["album"].as_str()?.to_string(),
            tracks,
        })
    }
}

/// What Imprint has reported so far, in the form the panel shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub status: String,
    pub fraction: Option<f32>,
    /// Plain-text lines, including the address to open if no browser appears.
    pub notes: Vec<String>,
    pub error: Option<String>,
    pub preview: Option<Preview>,
    /// The album record's address once every record has been read back.
    pub published: Option<String>,
}

impl Progress {
    pub fn apply(&mut self, line: Line) {
        let event = match line {
            Line::Text(text) => return self.notes.push(text),
            Line::Event(event) => event,
        };
        let count = |key: &str| event[key].as_u64().unwrap_or(0);
        match event["event"].as_str().unwrap_or("") {
            "imported" => self.status = format!("Read {} masters", count("tracks")),
            "encoded" => {
                self.status = format!("Encoded track {} of {}", count("track"), count("of"));
                self.fraction = Some(count("track") as f32 / count("of").max(1) as f32);
            }
            "planned" => match Preview::read(&event) {
                Some(preview) => {
                    self.status = "Preview ready".into();
                    self.fraction = None;
                    self.preview = Some(preview);
                }
                None => self.error = Some("Imprint sent a preview Leviathan could not read".into()),
            },
            "authorizing" => {
                self.status = "Finish signing in in your browser".into();
                self.fraction = None;
            }
            "uploading" => {
                self.status = format!("Uploading track {} of {}", count("track"), count("of"));
                self.fraction = Some(count("track").saturating_sub(1) as f32 / count("of").max(1) as f32);
            }
            "record" => self.status = format!("Verified {}", event["uri"].as_str().unwrap_or("record")),
            "complete" => {
                self.status = "Published".into();
                self.fraction = None;
                self.published = Some(event["album"].as_str().unwrap_or_default().to_string());
            }
            "error" => self.error = Some(event["message"].as_str().unwrap_or("Imprint reported an error").to_string()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("leviathan-album-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn album_with_two_tracks(dir: &Path) -> (PathBuf, Album) {
        let folder = dir.join("album");
        let mut album = Album::open(&folder).unwrap();
        for bytes in [b"first", b"again"] {
            fs::write(dir.join("song.wav"), bytes).unwrap();
            album.add(&folder, &dir.join("song.wav")).unwrap();
        }
        (folder, album)
    }

    #[test]
    fn queued_renders_are_copied_and_survive_reopening() {
        let dir = scratch("queue");
        let (folder, mut album) = album_with_two_tracks(&dir);
        // The same export path was rendered twice. Both takes are kept.
        assert_eq!(album.tracks[0].file, "song.wav");
        assert_eq!(album.tracks[1].file, "song-2.wav");
        assert_eq!(fs::read(folder.join("tracks/song.wav")).unwrap(), b"first");
        assert_eq!(fs::read(folder.join("tracks/song-2.wav")).unwrap(), b"again");
        assert!(album.add(&folder, &dir.join("missing.wav")).is_err());
        fs::write(dir.join("notes.txt"), b"x").unwrap();
        assert!(album.add(&folder, &dir.join("notes.txt")).is_err());
        album.title = "Deep Water".into();
        album.save(&folder).unwrap();
        assert_eq!(Album::open(&folder).unwrap(), album);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn staging_numbers_masters_in_play_order_and_writes_imprint_metadata() {
        let dir = scratch("stage");
        let (folder, mut album) = album_with_two_tracks(&dir);
        assert_eq!(album.problem(), Some("Give the album a title."));
        assert!(album.stage(&folder).is_err());
        album.title = " Deep Water ".into();
        album.artist = "Pattern Loading".into();
        album.tags = "ambient, , drone".into();
        album.tracks[1].title = "Second".into();
        album.tracks[1].description = "Later take.".into();
        album.tracks.swap(0, 1);
        fs::write(dir.join("front.PNG"), b"png").unwrap();
        album.cover = dir.join("front.PNG").to_string_lossy().into_owned();
        assert_eq!(album.problem(), None);

        let staged = album.stage(&folder).unwrap();
        assert_eq!(staged.masters, folder.join("release-01/masters"));
        assert_eq!(staged.plan, folder.join("release-01/plan"));
        assert!(!staged.plan.exists(), "Imprint needs a new plan directory");
        assert_eq!(fs::read(staged.masters.join("001.wav")).unwrap(), b"again");
        assert_eq!(fs::read(staged.masters.join("002.wav")).unwrap(), b"first");
        assert_eq!(fs::read(staged.masters.join("cover.png")).unwrap(), b"png");
        let meta: Value = serde_json::from_slice(&fs::read(&staged.meta).unwrap()).unwrap();
        assert_eq!(
            meta,
            json!({
                "title": "Deep Water",
                "artist": "Pattern Loading",
                "tags": ["ambient", "drone"],
                "cover": "cover.png",
                "tracks": [
                    {"file": "001.wav", "title": "Second", "description": "Later take."},
                    {"file": "002.wav", "title": "song"},
                ],
            })
        );
        // A second preview never reuses a folder Imprint has already written to.
        assert_eq!(album.stage(&folder).unwrap().masters, folder.join("release-02/masters"));

        let first_file = album.tracks[0].file.clone();
        album.cover = "cover.gif".into();
        assert!(album.stage(&folder).is_err());
        album.cover.clear();
        album.tracks[0].file = "../escape.wav".into();
        assert!(album.stage(&folder).is_err());

        // Fail after staging has started. Neither a partial release nor a
        // temporary directory may survive, and the next attempt reuses 03.
        album.tracks[0].file = "missing.wav".into();
        assert_eq!(album.stage(&folder).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(!folder.join("release-03").exists());
        assert!(!fs::read_dir(&folder).unwrap().any(|entry| {
            entry.unwrap().file_name().to_string_lossy().starts_with(".release-staging-")
        }));
        album.tracks[0].file = first_file;
        assert_eq!(album.stage(&folder).unwrap().masters, folder.join("release-03/masters"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hard_link_fallback_is_limited_to_unsupported_filesystems() {
        assert!(copy_is_safe_after_hard_link(&io::Error::from(
            io::ErrorKind::CrossesDevices
        )));
        assert!(copy_is_safe_after_hard_link(&io::Error::from(
            io::ErrorKind::Unsupported
        )));
        for kind in [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::NotFound,
            io::ErrorKind::AlreadyExists,
            io::ErrorKind::Other,
        ] {
            assert!(!copy_is_safe_after_hard_link(&io::Error::from(kind)));
        }
    }

    #[test]
    fn imprint_lines_become_progress_a_preview_and_a_result() {
        assert_eq!(parse("  \r"), None);
        assert_eq!(parse("To authenticate with your PDS, visit:"), Some(Line::Text("To authenticate with your PDS, visit:".into())));
        assert_eq!(parse("{\"not\":\"an event\"}"), Some(Line::Text("{\"not\":\"an event\"}".into())));

        let mut progress = Progress::default();
        for line in [
            r#"{"event":"imported","manifest":"m/imprint.json","tracks":2}"#,
            r#"{"event":"encoded","of":2,"track":1}"#,
        ] {
            progress.apply(parse(line).unwrap());
        }
        assert_eq!(progress.status, "Encoded track 1 of 2");
        assert_eq!(progress.fraction, Some(0.5));
        assert!(progress.preview.is_none());

        progress.apply(parse(
            r#"{"event":"planned","plan":"album/release-01/plan","sha256":"abc","publication":{"album":"Deep Water","tracks":[{"title":"One","artist":"P","duration":61},{"title":"Two","artist":"P","duration":5}]}}"#,
        ).unwrap());
        let preview = progress.preview.clone().expect("a planned event carries the preview");
        assert_eq!(preview.plan, PathBuf::from("album/release-01/plan"));
        assert_eq!(preview.sha256, "abc");
        assert_eq!(preview.album, "Deep Water");
        assert_eq!(preview.tracks[0], ("One".into(), "P".into(), 61));
        assert!(progress.published.is_none() && progress.error.is_none());

        for line in [
            r#"{"event":"authorizing","did":"did:plc:x"}"#,
            "https://pds.example/oauth/authorize?request=1",
            r#"{"event":"uploading","track":2,"of":2,"bytes":10}"#,
        ] {
            progress.apply(parse(line).unwrap());
        }
        assert_eq!(progress.notes, ["https://pds.example/oauth/authorize?request=1"]);
        assert_eq!(progress.fraction, Some(0.5));
        progress.apply(parse(r#"{"event":"complete","album":"at://did:plc:x/fm.plyr.list/k"}"#).unwrap());
        assert_eq!(progress.published.as_deref(), Some("at://did:plc:x/fm.plyr.list/k"));

        let mut failed = Progress::default();
        failed.apply(parse(r#"{"event":"planned","plan":"p","sha256":"abc"}"#).unwrap());
        assert!(failed.preview.is_none() && failed.error.is_some());
        failed.apply(parse(r#"{"event":"error","message":"expected a DID, not a handle"}"#).unwrap());
        assert_eq!(failed.error.as_deref(), Some("expected a DID, not a handle"));
    }

    /// A stand-in for Imprint that records its arguments and prints fixed events.
    #[cfg(unix)]
    fn fake_imprint(dir: &Path, body: &str) -> OsString {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("imprint");
        fs::write(&path, format!("#!/bin/sh\necho \"$@\" >> \"{}\"\n{body}\n", dir.join("calls").display())).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path.into()
    }

    #[cfg(unix)]
    fn wait(job: Job) -> (Progress, io::Result<()>) {
        let mut progress = Progress::default();
        while !job.is_finished() {
            thread::sleep(std::time::Duration::from_millis(5));
        }
        job.drain().for_each(|line| progress.apply(line));
        (progress, job.finish())
    }

    #[cfg(unix)]
    #[test]
    fn preview_runs_import_then_plan_and_publish_passes_the_reviewed_digest() {
        let dir = scratch("job");
        let help = "if [ \"$1\" = --help ]; then echo 'imprint [--json] import ALBUM [--meta FILE]'; exit 0; fi";
        let program = fake_imprint(&dir, &format!("{help}\nif [ \"$2\" = plan ]; then echo '{{\"event\":\"planned\",\"plan\":\"'\"$5\"'\",\"sha256\":\"abc\",\"publication\":{{\"album\":\"A\",\"tracks\":[]}}}}'; fi\nif [ \"$2\" = publish ]; then echo 'Listening on 127.0.0.1:1'; echo '{{\"event\":\"complete\",\"album\":\"at://x\"}}'; fi"));
        assert!(available(&program));
        assert!(!available(OsStr::new("/nonexistent/imprint")));

        let staged = Staged { masters: dir.join("m"), meta: dir.join("meta.json"), plan: dir.join("plan") };
        let (progress, result) = wait(Job::preview(program.clone(), &staged, " did:plc:x ").unwrap());
        result.unwrap();
        let preview = progress.preview.expect("the plan step reports a preview");
        assert_eq!(preview.plan, staged.plan);

        let (progress, result) = wait(Job::publish(program.clone(), &preview.plan, &preview.sha256).unwrap());
        result.unwrap();
        assert_eq!(progress.published.as_deref(), Some("at://x"));
        assert_eq!(progress.notes, ["Listening on 127.0.0.1:1"]);
        let calls = fs::read_to_string(dir.join("calls")).unwrap();
        let expected = format!(
            "--help\n--json import {m} --meta {meta}\n--json plan {m} did:plc:x {plan}\n--json publish {plan} --public abc\n",
            m = staged.masters.display(),
            meta = staged.meta.display(),
            plan = staged.plan.display()
        );
        assert_eq!(calls, expected);

        // A failed import stops the job before plan is run.
        let failing = fake_imprint(&dir, "echo '{\"event\":\"error\",\"message\":\"no supported audio files\"}'; exit 1");
        fs::remove_file(dir.join("calls")).unwrap();
        let (progress, result) = wait(Job::preview(failing, &staged, "did:plc:x").unwrap());
        assert!(result.is_err());
        assert_eq!(progress.error.as_deref(), Some("no supported audio files"));
        assert_eq!(fs::read_to_string(dir.join("calls")).unwrap().lines().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    /// End to end against a real Imprint and FFmpeg, offline. Run with
    /// `cargo test -p leviathan-app --lib album -- --ignored` when both are installed.
    #[test]
    #[ignore = "needs imprint (with --json) and ffmpeg on the search path"]
    fn real_imprint_builds_a_preview_and_refuses_a_wrong_digest() {
        let wait = |job: Job| {
            let mut progress = Progress::default();
            while !job.is_finished() {
                thread::sleep(std::time::Duration::from_millis(20));
            }
            job.drain().for_each(|line| progress.apply(line));
            (progress, job.finish())
        };
        assert!(available(&program()), "install Imprint or set LEVIATHAN_IMPRINT");
        let dir = scratch("real");
        let folder = dir.join("album");
        let mut album = Album::open(&folder).unwrap();
        for (name, seconds) in [("descent", "2"), ("surface", "1")] {
            let wav = dir.join(format!("{name}.wav"));
            let made = Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i"]).arg(format!("sine=duration={seconds}")).arg(&wav).status().unwrap();
            assert!(made.success());
            album.add(&folder, &wav).unwrap();
        }
        album.title = "Deep Water".into();
        album.artist = "Pattern Loading".into();
        album.tags = "ambient".into();
        album.tracks[0].title = "Descent".into();

        let staged = album.stage(&folder).unwrap();
        let (progress, result) = wait(Job::preview(program(), &staged, "did:plc:abcdefghijklmnopqrstuvwx").unwrap());
        result.unwrap();
        let preview = progress.preview.expect("Imprint planned the release");
        assert_eq!(preview.album, "Deep Water");
        assert_eq!(preview.tracks, [("Descent".into(), "Pattern Loading".into(), 2), ("surface".into(), "Pattern Loading".into(), 1)]);
        assert!(preview.plan.join("site/index.html").is_file());
        assert_eq!(preview.sha256.len(), 64);

        // The digest gate is Imprint's, and it fails before any sign-in or upload.
        let (progress, result) = wait(Job::publish(program(), &preview.plan, "0000").unwrap());
        assert!(result.is_err());
        assert!(progress.error.unwrap().contains("digest"));
        assert!(progress.published.is_none());

        // A handle in place of a DID is refused before anything is encoded.
        let staged = album.stage(&folder).unwrap();
        let (progress, result) = wait(Job::preview(program(), &staged, "patternloading.com").unwrap());
        assert!(result.is_err());
        assert!(progress.error.unwrap().contains("DID"));
        fs::remove_dir_all(dir).unwrap();
    }
}
