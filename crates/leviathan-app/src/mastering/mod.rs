// SPDX-License-Identifier: BSD-3-Clause
//! Offline mastering of finished stereo WAVs.
mod nonlinear;
mod spec;
mod stages;
#[cfg(test)]
mod tests;

use crate::probes::AtomicOutput;
use crate::wav::{encoded_frame, StereoWav, StereoWavReader, WavEncoding};
use leviathan_dsp::audio_analysis::StereoProbe;
use leviathan_dsp::eq::EqProcessor;
use nonlinear::{Nonlinear, ShaperStats};
use serde::Serialize;
use spec::Spec;
use stages::{Compressor, GainReduction, GainStats, Limiter, Stereo, PEAK_MARGIN_DB};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};

type Frame = [f32; 2];
const SILENCE: Frame = [0.0; 2];

fn amplitude_db(gain: f32) -> f32 {
    20.0 * gain.max(1e-9).log10()
}

fn db_gain(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

#[derive(Clone, Copy, Serialize)]
struct Levels {
    integrated_lufs: Option<f32>,
    lra_lu: Option<f32>,
    true_peak_dbtp: f32,
    plr_db: Option<f32>,
    #[serde(skip)]
    sample_peak_dbfs: f32,
}

fn meter(rate: u32) -> Box<StereoProbe> {
    let mut probe = crate::init_box(|slot| StereoProbe::init(slot, rate));
    probe.set_spectrum_enabled(false);
    probe
}

fn levels(probe: &mut StereoProbe) -> Levels {
    let reading = probe.finish();
    let true_peak_dbtp = reading.true_peak_dbtp[0].max(reading.true_peak_dbtp[1]);
    Levels {
        integrated_lufs: reading.integrated_lufs,
        lra_lu: reading.lra_lu,
        true_peak_dbtp,
        plr_db: reading.integrated_lufs.map(|lufs| true_peak_dbtp - lufs),
        sample_peak_dbfs: reading.peak_dbfs[0].max(reading.peak_dbfs[1]),
    }
}

#[derive(Serialize)]
struct StageStats {
    compressor: GainStats,
    saturation: ShaperStats,
    clipper: ShaperStats,
}

fn finite(frame: Frame) -> io::Result<Frame> {
    if frame.iter().all(|x| x.is_finite()) {
        Ok(frame)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Mastering produced a non-finite sample",
        ))
    }
}

fn prepare_frames(
    spec: &Spec,
    rate: u32,
    frames: u32,
    input: &mut impl FnMut() -> io::Result<Frame>,
    output: &mut impl FnMut(Frame) -> io::Result<()>,
) -> io::Result<StageStats> {
    let trim = db_gain(spec.trim.gain_db);
    let eq_settings = spec.eq.settings();
    let mut eq = [EqProcessor::default(), EqProcessor::default()];
    let mut compressor = Compressor::new(spec.compressor, rate);
    let mut nonlinear = Nonlinear::new(spec.saturation, spec.clipper, rate);
    let mut stereo = Stereo::new(spec.stereo, rate);
    let delay = nonlinear.delay();
    for i in 0..frames as usize + delay {
        let frame = if i < frames as usize {
            let mut frame = input()?;
            if spec.trim.enabled {
                frame = frame.map(|x| x * trim);
            }
            for (processor, settings) in eq.iter_mut().zip(eq_settings) {
                frame = processor.process(frame, settings, rate as f32);
            }
            finite(compressor.process(frame))?
        } else {
            SILENCE
        };
        let in_timeline = (delay / 2..frames as usize + delay / 2).contains(&i);
        let frame = nonlinear.process(frame, in_timeline);
        if i >= delay {
            output(finite(stereo.process(frame))?)?;
        }
    }
    let (saturation, clipper) = nonlinear.stats(frames);
    Ok(StageStats {
        compressor: compressor.reduction.stats(frames),
        saturation,
        clipper,
    })
}

#[derive(Clone, Copy)]
struct RenderSettings {
    rate: u32,
    frames: u32,
    limiter: spec::Limiter,
    encoding: WavEncoding,
}

impl RenderSettings {
    fn render_frames(
        self,
        gain_db: f32,
        post_gain: f32,
        mut input: impl FnMut() -> io::Result<Frame>,
        mut output: impl FnMut(Frame) -> io::Result<()>,
    ) -> io::Result<(Levels, Option<GainStats>)> {
        let in_gain = db_gain(gain_db);
        let mut limiter = self
            .limiter
            .enabled
            .then(|| Limiter::new(self.limiter, self.rate));
        let delay = limiter.as_ref().map_or(0, Limiter::delay);
        let mut probe = meter(self.rate);
        for i in 0..self.frames as usize + delay {
            let frame = if i < self.frames as usize {
                finite(input()?.map(|s| s * in_gain))?
            } else {
                SILENCE
            };
            let processed = if let Some(stage) = &mut limiter {
                stage.process(frame)
            } else {
                Some(frame)
            };
            if let Some(frame) = processed {
                let frame = finite(frame.map(|s| s * post_gain))?;
                output(frame)?;
                probe.push(encoded_frame(self.encoding, frame));
            }
        }
        let limiter_stats = limiter.map(|l| l.reduction.stats(self.frames));
        Ok((levels(&mut probe), limiter_stats))
    }

    fn render(
        self,
        prepared: &mut AtomicOutput,
        destination: Option<&Path>,
        gain_db: f32,
        post_gain: f32,
    ) -> io::Result<Render> {
        let mut source = BufReader::new(prepared.read_back()?);
        let mut file = destination.map(AtomicOutput::new).transpose()?;
        let mut wav = file
            .as_mut()
            .map(|f| StereoWav::new(f.writer(), self.encoding, self.rate, self.frames))
            .transpose()?;
        let (levels, limiter) = self.render_frames(
            gain_db,
            post_gain,
            || {
                let mut bytes = [0; 8];
                source.read_exact(&mut bytes)?;
                Ok([
                    f32::from_le_bytes(bytes[..4].try_into().unwrap()),
                    f32::from_le_bytes(bytes[4..].try_into().unwrap()),
                ])
            },
            |frame| {
                if let Some(wav) = &mut wav {
                    wav.write_frame(frame)?;
                }
                Ok(())
            },
        )?;
        if let Some(wav) = wav {
            wav.finish()?;
        }
        Ok(Render {
            levels,
            limiter,
            file,
            safety_trim_db: 0.0,
        })
    }

    fn master(
        self,
        prepared: &mut AtomicOutput,
        destination: Option<&Path>,
        gain_db: f32,
    ) -> io::Result<Render> {
        let mut safety_trim_db = 0.0;
        // The output gets checked after gain modulation and encoding, including
        // the reconstructed tail. Re-render with a scalar trim if needed.
        for _ in 0..4 {
            let mut result =
                self.render(prepared, destination, gain_db, db_gain(safety_trim_db))?;
            if !self.limiter.enabled || result.levels.true_peak_dbtp <= self.limiter.ceiling_dbtp {
                result.safety_trim_db = safety_trim_db;
                return Ok(result);
            }
            safety_trim_db +=
                self.limiter.ceiling_dbtp - result.levels.true_peak_dbtp - PEAK_MARGIN_DB;
        }
        Err(io::Error::other(
            "Mastering limiter could not hold its true-peak ceiling",
        ))
    }
}

struct Render {
    levels: Levels,
    limiter: Option<GainStats>,
    file: Option<AtomicOutput>,
    safety_trim_db: f32,
}

fn target_gain(target: f32, mut measure: impl FnMut(f32) -> io::Result<Levels>) -> io::Result<f32> {
    let mut gain = 0.0;
    let mut best = (f32::INFINITY, 0.0);
    let (mut low, mut high) = (-60.0, 60.0);
    for _ in 0..8 {
        let measured = measure(gain)?;
        let Some(loudness) = measured.integrated_lufs else {
            if measured.true_peak_dbtp <= -170.0 || gain >= high {
                break;
            }
            low = gain;
            gain = (gain + 20.0).min(high);
            continue;
        };
        let diff = target - loudness;
        if diff.abs() < best.0 {
            best = (diff.abs(), gain);
        }
        if best.0 <= 0.10 {
            break;
        }
        if diff > 0.0 {
            low = gain;
        } else {
            high = gain;
        }
        let next = (gain + diff).clamp(-60.0, 60.0);
        let next = if next > high || next < low {
            (low + high) * 0.5
        } else {
            next
        };
        if (gain - next).abs() < 0.01 {
            break;
        }
        gain = next;
    }
    Ok(best.1)
}

fn matched_render(
    settings: RenderSettings,
    prepared: &mut AtomicOutput,
    destination: &Path,
    master: &Render,
    gain_db: f32,
    input_lufs: f32,
) -> io::Result<(Render, Option<f32>)> {
    // Stay just under the input reading to allow for the loudness gate and rounding.
    let goal = input_lufs - 0.05;
    let ceiling = settings
        .limiter
        .enabled
        .then_some(settings.limiter.ceiling_dbtp);
    let safe = |r: &Render| {
        r.levels
            .integrated_lufs
            .is_none_or(|lufs| lufs <= input_lufs)
            && ceiling.is_none_or(|ceiling| r.levels.true_peak_dbtp <= ceiling)
    };
    let mut cap = 60.0_f32;
    if let Some(ceiling) = ceiling {
        cap = cap
            .min(ceiling - PEAK_MARGIN_DB - master.levels.true_peak_dbtp)
            .max(0.0);
    }
    if settings.encoding == WavEncoding::Pcm16 {
        cap = cap.min((-0.002 - master.levels.sample_peak_dbfs).max(0.0));
    }
    let mut change = master
        .levels
        .integrated_lufs
        .map_or(20.0, |lufs| goal - lufs)
        .min(cap);
    let mut best: Option<(Render, f32)> = None;
    for _ in 0..8 {
        let result = settings.render(
            prepared,
            Some(destination),
            gain_db,
            db_gain(master.safety_trim_db + change),
        )?;
        let loudness = result.levels.integrated_lufs.unwrap_or(f32::NEG_INFINITY);
        let is_safe = safe(&result);
        let next = if let Some(ceiling) = ceiling.filter(|&c| result.levels.true_peak_dbtp > c) {
            change + ceiling - result.levels.true_peak_dbtp - PEAK_MARGIN_DB
        } else if loudness.is_finite() {
            (change + (goal - loudness).clamp(-20.0, 20.0)).min(cap)
        } else {
            (change + 20.0).min(cap)
        };
        if is_safe && goal - loudness <= 0.10 {
            return Ok((result, Some(change)));
        }
        if is_safe
            && best
                .as_ref()
                .is_none_or(|(b, _)| result.levels.integrated_lufs > b.levels.integrated_lufs)
        {
            best = Some((result, change));
        }
        if (change - next).abs() < 0.01 {
            break;
        }
        change = next;
    }
    if let Some((best, change)) = best {
        return Ok((best, Some(change)));
    }
    let silent = settings.render(prepared, Some(destination), gain_db, 0.0)?;
    Ok((silent, None))
}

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
    gain_db: Option<f32>,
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
    spec: &'a Path,
    output: &'a Path,
    stats: Option<&'a Path>,
    matched: Option<PathBuf>,
    encoding: WavEncoding,
    rate: Option<u32>,
}

fn normalized(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Ok(parent.canonicalize()?.join(path.file_name().ok_or(e)?))
        }
        Err(e) => Err(e),
    }
}

impl Request<'_> {
    fn check_paths(&self) -> Result<(), String> {
        let mut used = vec![
            normalized(self.input)
                .map_err(|e| format!("Input WAV {}: {e}", self.input.display()))?,
            normalized(self.spec)
                .map_err(|e| format!("Master spec {}: {e}", self.spec.display()))?,
        ];
        for path in [Some(self.output), self.stats, self.matched.as_deref()]
            .into_iter()
            .flatten()
        {
            if path.is_dir() {
                return Err(format!(
                    "Mastering output needs a file path, got folder {}",
                    path.display()
                ));
            }
            let absolute =
                normalized(path).map_err(|e| format!("Output {}: {e}", path.display()))?;
            if used.contains(&absolute) {
                return Err(format!(
                    "Mastering needs separate input, spec and output paths, got {}",
                    path.display()
                ));
            }
            used.push(absolute);
        }
        Ok(())
    }

    fn run(self) -> Result<(), String> {
        self.check_paths()?;
        let spec: Spec = std::fs::File::open(self.spec)
            .map_err(|e| format!("Read master spec {}: {e}", self.spec.display()))
            .and_then(|f| {
                serde_json::from_reader(BufReader::new(f))
                    .map_err(|e| format!("Invalid master spec {}: {e}", self.spec.display()))
            })?;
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
        self.write_outputs(&spec, &mut input)
            .map_err(|e| format!("Mastering failed: {e}"))
    }

    fn write_outputs(self, spec: &Spec, input: &mut StereoWavReader) -> io::Result<()> {
        let rate = input.rate;
        let frames = input.frames;
        let settings = RenderSettings {
            rate,
            frames,
            limiter: spec.limiter,
            encoding: self.encoding,
        };
        let mut before = meter(rate);
        // Spool once so target and comparison renders can replay the chain at
        // different limiter input levels using bounded memory.
        let mut prepared = AtomicOutput::new(self.output)?;
        let stages = prepare_frames(
            spec,
            rate,
            frames,
            &mut || {
                let frame = input.read_frame()?;
                before.push(frame);
                Ok(frame)
            },
            &mut |frame| {
                prepared
                    .writer()
                    .write_all(frame.map(f32::to_le_bytes).as_flattened())
            },
        )?;
        let input = levels(&mut before);
        let match_lufs = if self.matched.is_some() {
            Some(input.integrated_lufs.ok_or_else(|| {
                io::Error::other(
                    "Cannot match loudness because input integrated LUFS is unavailable",
                )
            })?)
        } else {
            None
        };
        let target_lufs = spec.target_lufs();
        let gain = if let Some(target) = target_lufs {
            target_gain(target, |gain| {
                Ok(settings.master(&mut prepared, None, gain)?.levels)
            })?
        } else {
            0.0
        };
        let master = settings.master(&mut prepared, Some(self.output), gain)?;
        let matched = if let Some((path, lufs)) = self.matched.as_deref().zip(match_lufs) {
            Some(matched_render(
                settings,
                &mut prepared,
                path,
                &master,
                gain,
                lufs,
            )?)
        } else {
            None
        };
        let target_reached = target_lufs.map(|t| {
            master
                .levels
                .integrated_lufs
                .is_some_and(|a| (a - t).abs() <= 0.5)
        });
        let stats = if let Some(path) = self.stats {
            let mut staged = AtomicOutput::new(path)?;
            let report = Report {
                schema_version: 1,
                sample_rate_hz: rate,
                frames,
                encoding: match self.encoding {
                    WavEncoding::Pcm16 => "pcm16",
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
                        .then_some(master.levels.true_peak_dbtp <= spec.limiter.ceiling_dbtp),
                    safety_trim_db: master.safety_trim_db,
                    gain: master
                        .limiter
                        .unwrap_or_else(|| GainReduction::default().stats(frames)),
                },
                target_lufs,
                target_reached,
                gain_into_limiter_db: gain,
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
        spec,
        output,
        stats,
        matched,
        encoding,
        rate,
    }
    .run()
}
