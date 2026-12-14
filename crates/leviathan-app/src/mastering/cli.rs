// SPDX-License-Identifier: BSD-3-Clause
use super::*;
use crate::probes::GainReduction;
use crate::wav::StereoWavReader;
use std::path::PathBuf;

#[derive(Serialize)]
struct LimiterStats {
    enabled: bool,
    ceiling_dbtp: Option<f32>,
    ceiling_held: Option<bool>,
    safety_trim_db: f32,
    #[serde(flatten)]
    gain: GainStats,
}

#[derive(Serialize)]
struct MatchedStats {
    #[serde(flatten)]
    levels: Levels,
    gain_db: f32,
}

#[derive(Serialize)]
struct Report {
    schema_version: u32,
    sample_rate_hz: u32,
    frames: u32,
    encoding: &'static str,
    input: Levels,
    output: Levels,
    matched: Option<MatchedStats>,
    #[serde(flatten)]
    stages: StageStats,
    limiter: LimiterStats,
    target_lufs: Option<f32>,
    target_reached: Option<bool>,
    gain_into_limiter_db: f32,
}

struct Request<'a> {
    input: &'a Path,
    spec: Option<&'a Path>,
    project: Option<&'a Path>,
    output: &'a Path,
    stats: Option<&'a Path>,
    matched: Option<PathBuf>,
    encoding: WavEncoding,
    rate: Option<u32>,
}

pub(super) fn normalized(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let absolute = std::path::absolute(path)?;
            // Resolve symlinks in the existing prefix before normalizing the suffix.
            for ancestor in absolute.ancestors().skip(1) {
                match ancestor.canonicalize() {
                    Ok(mut resolved) => {
                        for component in absolute.strip_prefix(ancestor).unwrap().components() {
                            match component {
                                std::path::Component::ParentDir => { resolved.pop(); }
                                std::path::Component::Normal(name) => resolved.push(name),
                                _ => {}
                            }
                        }
                        return Ok(resolved);
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(e),
                }
            }
            Err(e)
        }
        Err(e) => Err(e),
    }
}

impl Request<'_> {
    fn check_paths(&self) -> Result<(), String> {
        let mut used = Vec::new();
        for (kind, path) in [
            ("input WAV", Some(self.input)),
            ("loaded mastering spec", self.spec),
            ("open Leviathan project", self.project),
        ] {
            if let Some(path) = path {
                let absolute = normalized(path)
                    .map_err(|e| format!("Resolve {kind} {}: {e}", path.display()))?;
                used.push((kind, absolute));
            }
        }
        for (kind, path) in [
            ("master WAV", Some(self.output)),
            ("matched WAV", self.matched.as_deref()),
            ("report JSON", self.stats),
        ] {
            let Some(path) = path else { continue };
            if path.is_dir() {
                return Err(format!(
                    "Mastering output needs a file path, got folder {}",
                    path.display()
                ));
            }
            let absolute =
                normalized(path).map_err(|e| format!("Output {}: {e}", path.display()))?;
            if let Some((existing, _)) = used.iter().find(|(_, used)| *used == absolute) {
                return Err(format!(
                    "Refusing to overwrite the {existing} with the {kind} at {}",
                    path.display()
                ));
            }
            used.push((kind, absolute));
        }
        Ok(())
    }

    fn run(self) -> Result<(), String> {
        let path = self.spec.ok_or("Master spec path is required")?;
        let spec: Spec = std::fs::File::open(path)
            .map_err(|e| format!("Read master spec {}: {e}", path.display()))
            .and_then(|f| {
                serde_json::from_reader(BufReader::new(f))
                    .map_err(|e| format!("Invalid master spec {}: {e}", path.display()))
            })?;
        self.run_spec(&spec)
    }

    fn run_spec(self, spec: &Spec) -> Result<(), String> {
        self.check_paths()?;
        spec.validate()?;
        let mut input = StereoWavReader::open(self.input)
            .map_err(|e| format!("Input WAV {}: {e}", self.input.display()))?;
        let rate = input.rate;
        if !matches!(rate, 44_100 | 48_000 | 88_200 | 96_000 | 176_400 | 192_000) {
            return Err(format!("Unsupported mastering sample rate {rate} Hz. Use 44.1, 48, 88.2, 96, 176.4 or 192 kHz"));
        }
        if self.rate.is_some_and(|requested| requested != rate) {
            return Err(format!(
                "Mastering uses the input WAV's sample rate ({rate} Hz)"
            ));
        }
        if input.frames > self.encoding.max_frames() {
            return Err("Mastering output exceeds the RIFF/WAV size limit".into());
        }
        self.write_outputs(spec, &mut input)
            .map_err(|e| format!("Mastering failed: {e}"))
    }

    fn write_outputs(self, spec: &Spec, input: &mut StereoWavReader) -> io::Result<()> {
        let rate = input.rate;
        let frames = input.frames;
        let mut before = meter(rate);
        let Mastered {
            render: mut master,
            gain_db,
            stages,
        } = master_audio(spec, rate, frames, self.encoding, self.output, || {
            let frame = input.read_frame()?;
            before.push(frame);
            Ok(frame)
        })?;
        let input = levels(&mut before);
        let matched = self
            .matched
            .as_deref()
            .map(|path| matched_render(&mut master, path, self.encoding, spec, input))
            .transpose()?;
        let target_lufs = spec.target_lufs();
        let target_reached =
            target_lufs.map(|target| target_hit(master.levels, target, spec.limiter.ceiling_dbtp));
        let stats = if let Some(path) = self.stats {
            let mut staged = AtomicOutput::new(path)?;
            let report = Report {
                schema_version: 1,
                sample_rate_hz: rate,
                frames,
                encoding: match self.encoding {
                    WavEncoding::Pcm16 => "pcm16",
                    WavEncoding::Pcm24 => "pcm24",
                    WavEncoding::Float32 => "float32",
                },
                input,
                output: master.levels,
                matched: matched.as_ref().map(|(m, gain_db)| MatchedStats {
                    levels: m.levels,
                    gain_db: *gain_db,
                }),
                stages,
                limiter: LimiterStats {
                    enabled: spec.limiter.enabled,
                    ceiling_dbtp: spec.limiter.enabled.then_some(spec.limiter.ceiling_dbtp),
                    ceiling_held: spec
                        .limiter
                        .enabled
                        .then_some(holds_ceiling(master.levels, spec.limiter.ceiling_dbtp)),
                    safety_trim_db: master.safety_trim_db,
                    gain: master
                        .limiter
                        .unwrap_or_else(|| GainReduction::default().stats(frames)),
                },
                target_lufs,
                target_reached,
                gain_into_limiter_db: gain_db,
            };
            serde_json::to_writer_pretty(staged.writer(), &report)?;
            staged.writer().write_all(b"\n")?;
            Some(staged)
        } else {
            None
        };
        master.file.expect("master WAV was staged").publish()?;
        if let Some((matched, _)) = matched {
            matched.file.expect("matched WAV was staged").publish()?;
        }
        if let Some(stats) = stats {
            stats.publish()?;
        }
        println!("Mastered WAV: {}", self.output.display());
        if let Some(path) = self.matched {
            println!("Matched WAV: {}", path.display());
        }
        if let Some(target) = target_lufs {
            if let Some(actual) = master.levels.integrated_lufs {
                println!(
                    "Integrated loudness: {actual:.2} LUFS (target {target:.2}, reached: {})",
                    target_reached.unwrap_or(false)
                );
            } else {
                println!("Integrated loudness unavailable (target {target:.2} LUFS)");
            }
        }
        Ok(())
    }
}

struct MatchedRender {
    levels: Levels,
    file: Option<AtomicOutput>,
}

fn render_match(
    master: &mut AtomicOutput,
    destination: Option<&Path>,
    encoding: WavEncoding,
    gain_db: f32,
) -> io::Result<MatchedRender> {
    let mut source = StereoWavReader::from_file(master.read_back()?).map_err(io::Error::other)?;
    let mut file = destination.map(AtomicOutput::new).transpose()?;
    let mut wav = file
        .as_mut()
        .map(|f| StereoWav::new(f.writer(), encoding, source.rate, source.frames))
        .transpose()?;
    let mut probe = meter(source.rate);
    let mut encoder = Encoder::new(encoding);
    let gain = db_gain(gain_db);
    for _ in 0..source.frames {
        let frame = encoder.encode(source.read_frame()?.map(|sample| sample * gain))?;
        probe.push(frame);
        if let Some(wav) = &mut wav {
            wav.write_frame(frame)?;
        }
    }
    if let Some(wav) = wav {
        wav.finish()?;
    }
    Ok(MatchedRender {
        levels: encoder.finish(&mut probe),
        file,
    })
}

fn matched_render(
    master: &mut Render,
    destination: &Path,
    encoding: WavEncoding,
    spec: &Spec,
    input: Levels,
) -> io::Result<(MatchedRender, f32)> {
    let input_lufs = input.integrated_lufs.ok_or_else(|| {
        io::Error::other("Cannot match loudness because input integrated LUFS is unavailable")
    })?;
    let master_lufs = master.levels.integrated_lufs.ok_or_else(|| {
        io::Error::other(
            "Cannot match loudness because the encoded master has no measurable integrated LUFS",
        )
    })?;
    let limit = input.true_peak_dbtp.min(if spec.limiter.enabled {
        spec.limiter.ceiling_dbtp
    } else {
        0.0
    });
    let goal = input_lufs - 0.05;
    let safe = |levels: Levels| {
        holds_ceiling(levels, limit)
            && levels
                .integrated_lufs
                .is_some_and(|lufs| lufs <= input_lufs)
    };
    let cap = (limit - 0.02 - master.levels.true_peak_dbtp)
        .min(-0.02 - master.levels.sample_peak_dbfs)
        .min(60.0);
    let mut gain = (goal - master_lufs).min(cap);
    let file = master.file.as_mut().expect("master WAV was staged");
    let mut best: Option<(f32, f32)> = None;
    for _ in 0..8 {
        let measured = render_match(file, None, encoding, gain)?.levels;
        let loudness = measured.integrated_lufs.unwrap_or(f32::NEG_INFINITY);
        if safe(measured) {
            if best.is_none_or(|(_, previous)| loudness > previous) {
                best = Some((gain, loudness));
            }
            if goal - loudness <= 0.10 {
                break;
            }
        }
        let next = if !holds_ceiling(measured, limit) {
            gain - (measured.true_peak_dbtp - limit).max(0.0) - 0.10
        } else if loudness.is_finite() {
            (gain + (goal - loudness).clamp(-20.0, 20.0)).min(cap)
        } else {
            (gain + 10.0).min(cap)
        };
        if (gain - next).abs() < 0.01 {
            break;
        }
        gain = next;
    }
    let (gain, _) = best.ok_or_else(|| io::Error::other(format!(
        "Cannot match loudness: no measurable output stayed at or below {input_lufs:.2} LUFS and {limit:.2} dBTP"
    )))?;
    let rendered = render_match(file, Some(destination), encoding, gain)?;
    if !safe(rendered.levels) {
        return Err(io::Error::other(
            "Matched WAV exceeded the input loudness or true-peak limit",
        ));
    }
    Ok((rendered, gain))
}

pub(crate) fn run_cli(args: &[String]) -> Result<(), String> {
    use crate::{cli_argument, cli_parity::parse_render_wav_encoding};
    let input = cli_argument(args, 1)
        .map(Path::new)
        .ok_or("--master requires an input WAV")?;
    let (mut spec, mut output, mut stats, mut rate) = (None, None, None, None);
    let mut match_loudness = false;
    let mut encoding = WavEncoding::Pcm16;
    let mut i = 2;
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--master-spec" | "--render-wav" | "--stats-json" => {
                let path = cli_argument(args, i + 1)
                    .map(Path::new)
                    .ok_or_else(|| format!("{flag} requires a file path"))?;
                let slot = match flag {
                    "--master-spec" => &mut spec,
                    "--render-wav" => &mut output,
                    _ => &mut stats,
                };
                if slot.replace(path).is_some() {
                    return Err(format!("{flag} was given more than once"));
                }
                i += 2;
            }
            "--match-loudness" => {
                match_loudness = true;
                i += 1;
            }
            "--rate" => {
                let value = cli_argument(args, i + 1).ok_or("--rate requires Hz")?;
                rate = Some(
                    value
                        .parse()
                        .map_err(|_| format!("Invalid --rate {value:?}"))?,
                );
                i += 2;
            }
            flag if parse_render_wav_encoding(flag).is_some() => {
                encoding = parse_render_wav_encoding(flag).unwrap();
                i += 1;
            }
            _ => return Err(format!("Unknown --master flag {flag:?}")),
        }
    }
    let output = output.ok_or("--master requires --render-wav OUT.wav")?;
    let spec = spec.ok_or("--master requires --master-spec SPEC.json")?;
    let matched = match_loudness.then(|| output.with_extension("matched.wav"));
    Request {
        input,
        spec: Some(spec),
        project: None,
        output,
        stats,
        matched,
        encoding,
        rate,
    }
    .run()
}

/// The desktop GUI uses the exact same validation, DSP, reporting, and atomic
/// publishing path as `--master`, with its in-memory (possibly unsaved) spec.
pub(super) fn render_gui(
    input: &Path,
    spec: &Spec,
    spec_path: Option<&Path>,
    project_path: Option<&Path>,
    output: &Path,
    stats: Option<&Path>,
    matched: bool,
    encoding: WavEncoding,
) -> Result<(), String> {
    Request {
        input,
        spec: spec_path,
        project: project_path,
        output,
        stats,
        matched: matched.then(|| output.with_extension("matched.wav")),
        encoding,
        rate: None,
    }
    .run_spec(spec)
}
