// SPDX-License-Identifier: BSD-3-Clause
//! Offline mastering of finished stereo WAVs.
#[cfg(not(target_os = "android"))]
mod cli;
#[cfg(not(target_os = "android"))]
mod gui;
#[cfg(not(target_os = "android"))]
pub(crate) use gui::{MasteringUi, Playback};
mod nonlinear;
mod spec;
mod stages;
#[cfg(all(test, not(target_os = "android")))]
mod tests;

use crate::probes::{AtomicOutput, GainReduction, GainStats};
use crate::wav::{encoded_frame, StereoWav, WavEncoding};
#[cfg(not(target_os = "android"))]
pub(crate) use cli::run_cli;
use leviathan_dsp::audio_analysis::StereoProbe;
use leviathan_dsp::dynamics::{Compressor, Stereo};
use leviathan_dsp::eq::EqProcessor;
use nonlinear::{Nonlinear, ShaperStats};
use serde::Serialize;
pub(crate) use spec::Spec;
use stages::{Limiter, PEAK_MARGIN_DB};
use std::io::{self, BufReader, Read, Write};
use std::path::Path;
use std::sync::mpsc::{sync_channel, SyncSender};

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
    #[cfg_attr(target_os = "android", allow(dead_code))]
    sample_peak_dbfs: f32,
    clipped: bool,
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
        clipped: reading.peak_dbfs.iter().any(|&peak| peak > 0.0),
    }
}

#[derive(Serialize)]
struct StageStats {
    compressor: GainStats,
    saturation: SaturationStats,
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

// Keep the same floor used by the native DSP's one-poles.
fn flush_tail(sample: f32) -> f32 {
    if sample.abs() < 1e-20 {
        0.0
    } else {
        sample
    }
}

struct Scratch(AtomicOutput);

impl Scratch {
    fn new(destination: &Path) -> io::Result<Self> {
        Ok(Self(AtomicOutput::new(destination)?))
    }

    fn write_frame(&mut self, frame: Frame) -> io::Result<()> {
        self.0
            .writer()
            .write_all(frame.map(f32::to_le_bytes).as_flattened())
    }

    fn reader(&mut self) -> io::Result<impl FnMut() -> io::Result<Frame> + use<>> {
        let mut source = BufReader::new(self.0.read_back()?);
        Ok(move || {
            let mut bytes = [0; 8];
            source.read_exact(&mut bytes)?;
            Ok([
                f32::from_le_bytes(bytes[..4].try_into().unwrap()),
                f32::from_le_bytes(bytes[4..].try_into().unwrap()),
            ])
        })
    }
}

#[derive(Serialize)]
struct SaturationStats {
    #[serde(flatten)]
    activity: ShaperStats,
    compensation_db: f32,
}

fn shape_frames(
    shaper: &mut Nonlinear,
    frames: u32,
    input: &mut impl FnMut() -> io::Result<Frame>,
    output: &mut impl FnMut(Frame) -> io::Result<()>,
) -> io::Result<()> {
    let delay = shaper.delay();
    for i in 0..frames as usize + delay {
        let frame = if i < frames as usize {
            input()?
        } else {
            SILENCE
        };
        let in_timeline = (delay / 2..frames as usize + delay / 2).contains(&i);
        let frame = shaper.process(frame, in_timeline);
        if i >= delay {
            output(finite(frame)?)?;
        }
    }
    Ok(())
}

fn saturation_compensation(before: &mut StereoProbe, after: &mut StereoProbe) -> f32 {
    let before = before.finish();
    let after = after.finish();
    if let Some((dry, wet)) = before.integrated_lufs.zip(after.integrated_lufs) {
        dry - wet
    } else {
        let rms_db = |levels: [f32; 2]| {
            let [l, r] = levels.map(db_gain);
            amplitude_db(l.hypot(r))
        };
        rms_db(before.rms_dbfs) - rms_db(after.rms_dbfs)
    }
}

fn prepare_frames(
    spec: &Spec,
    rate: u32,
    frames: u32,
    scratch_location: &Path,
    mut input: impl FnMut() -> io::Result<Frame>,
    mut output: impl FnMut(Frame) -> io::Result<()>,
) -> io::Result<StageStats> {
    let trim = if spec.trim.enabled {
        db_gain(spec.trim.gain_db)
    } else {
        1.0
    };
    let eq_settings = spec.eq.settings();
    let mut eq = [EqProcessor::default(), EqProcessor::default()];
    let mut compressor = Compressor::new(spec.compressor, rate as f32);
    let mut compressor_reduction = GainReduction::default();
    let mut front = || {
        let mut frame = input()?.map(|x| x * trim);
        for (processor, settings) in eq.iter_mut().zip(eq_settings) {
            frame = processor.process(frame, settings, rate as f32);
        }
        let frame = compressor.process(frame);
        compressor_reduction.record(compressor.reduction_db());
        finite(frame)
    };
    let mut saturation = Nonlinear::new(spec.saturation, spec::Clipper::default(), rate);
    let mut clipper = Nonlinear::new(spec::Saturation::default(), spec.clipper, rate);
    let mut stereo = Stereo::new(spec.stereo, rate as f32);
    let mut write = |frame| output(finite(stereo.process(frame))?);
    let mut compensation_db = 0.0;
    if saturation.delay() > 0 {
        let mut saturated = Scratch::new(scratch_location)?;
        let mut before = meter(rate);
        let mut after = meter(rate);
        shape_frames(
            &mut saturation,
            frames,
            &mut || {
                let frame = front()?;
                before.push(frame);
                Ok(frame)
            },
            &mut |frame| {
                after.push(frame);
                saturated.write_frame(frame)
            },
        )?;
        compensation_db = saturation_compensation(&mut before, &mut after);
        let compensation = db_gain(compensation_db);
        let mut read = saturated.reader()?;
        shape_frames(
            &mut clipper,
            frames,
            &mut || finite(read()?.map(|s| s * compensation)),
            &mut write,
        )?;
    } else {
        shape_frames(&mut clipper, frames, &mut front, &mut write)?;
    }
    let (saturation, _) = saturation.stats(frames);
    let (_, clipper) = clipper.stats(frames);
    Ok(StageStats {
        compressor: compressor_reduction.stats(frames),
        saturation: SaturationStats {
            activity: saturation,
            compensation_db,
        },
        clipper,
    })
}

struct Encoder {
    rng: u32,
    encoding: WavEncoding,
    clipped: bool,
}

impl Encoder {
    fn new(encoding: WavEncoding) -> Self {
        Self {
            rng: 0x2eb6_935d,
            encoding,
            clipped: false,
        }
    }

    fn uniform(&mut self) -> f32 {
        self.rng = self.rng.wrapping_add(0x9e37_79b9);
        (leviathan_core::lowbias32(self.rng) >> 8) as f32 * (1.0 / 16_777_216.0)
    }

    fn encode(&mut self, frame: Frame) -> io::Result<Frame> {
        let frame = finite(frame)?;
        if self.encoding == WavEncoding::Pcm24 {
            // Keep sub-LSB dither intact near full scale until the final rounding.
            const SCALE: f64 = 8_388_608.0;
            return Ok(frame.map(|s| {
                let raw = f64::from(s) * SCALE;
                let code = (raw + f64::from(self.uniform()) - f64::from(self.uniform())).round();
                let range = -SCALE..=SCALE - 1.0;
                self.clipped |= !range.contains(&raw) || !range.contains(&code);
                (code.clamp(-SCALE, SCALE - 1.0) / SCALE) as f32
            }));
        }
        if self.encoding == WavEncoding::Pcm16 {
            const LSB: f32 = 1.0 / 32_768.0;
            let dithered = frame.map(|s| s + (self.uniform() - self.uniform()) * LSB);
            self.clipped |= frame.iter().any(|&s| !(-1.0..=1.0 - LSB).contains(&s))
                || dithered
                    .iter()
                    .any(|&s| !(-1.0 - 0.5 * LSB..1.0 - 0.5 * LSB).contains(&s));
            Ok(encoded_frame(self.encoding, dithered))
        } else {
            self.clipped |= frame.iter().any(|s| s.abs() > 1.0);
            Ok(frame)
        }
    }

    fn finish(self, probe: &mut StereoProbe) -> Levels {
        let mut reading = levels(probe);
        reading.clipped |= self.clipped;
        reading
    }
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
        let mut encoder = Encoder::new(self.encoding);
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
                let frame = encoder.encode(frame.map(|s| s * post_gain))?;
                output(frame)?;
                probe.push(frame);
            }
        }
        let limiter_stats = limiter.map(|l| l.reduction.stats(self.frames));
        Ok((encoder.finish(&mut probe), limiter_stats))
    }

    fn render(
        self,
        prepared: &mut Scratch,
        destination: Option<&Path>,
        gain_db: f32,
        post_gain: f32,
    ) -> io::Result<Render> {
        let mut file = destination.map(AtomicOutput::new).transpose()?;
        let mut wav = file
            .as_mut()
            .map(|f| StereoWav::new(f.writer(), self.encoding, self.rate, self.frames))
            .transpose()?;
        let (levels, limiter) =
            self.render_frames(gain_db, post_gain, prepared.reader()?, |frame| {
                if let Some(wav) = &mut wav {
                    wav.write_frame(frame)?;
                }
                Ok(())
            })?;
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
        prepared: &mut Scratch,
        destination: Option<&Path>,
        gain_db: f32,
    ) -> io::Result<Render> {
        if self.limiter.enabled {
            verified_limiter(self.limiter.ceiling_dbtp, |post_gain| {
                self.render(prepared, destination, gain_db, post_gain)
            })
        } else {
            self.render(prepared, destination, gain_db, 1.0)
        }
    }
}

struct Render {
    levels: Levels,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    limiter: Option<GainStats>,
    file: Option<AtomicOutput>,
    safety_trim_db: f32,
}

fn holds_ceiling(levels: Levels, ceiling: f32) -> bool {
    !levels.clipped && levels.true_peak_dbtp <= ceiling
}

fn verified_limiter(
    ceiling: f32,
    mut render: impl FnMut(f32) -> io::Result<Render>,
) -> io::Result<Render> {
    let mut safety_trim_db = 0.0;
    for _ in 0..4 {
        let mut result = render(db_gain(safety_trim_db))?;
        if holds_ceiling(result.levels, ceiling) {
            result.safety_trim_db = safety_trim_db;
            return Ok(result);
        }
        let overshoot = (result.levels.true_peak_dbtp - ceiling).max(0.0);
        safety_trim_db -= overshoot + PEAK_MARGIN_DB;
    }
    Err(io::Error::other(
        "Mastering limiter could not hold its true-peak ceiling without clipping",
    ))
}

const TARGET_GAIN_MIN_DB: f32 = -60.0;
const TARGET_GAIN_MAX_DB: f32 = 12.0;
const TARGET_TOLERANCE_LU: f32 = 0.5;

fn target_hit(levels: Levels, target: f32, ceiling: f32) -> bool {
    holds_ceiling(levels, ceiling)
        && levels
            .integrated_lufs
            .is_some_and(|value| (value - target).abs() <= TARGET_TOLERANCE_LU)
}

fn target_gain(
    target: f32,
    ceiling: f32,
    mut measure: impl FnMut(f32) -> io::Result<Levels>,
) -> io::Result<f32> {
    let mut best: Option<(f32, f32)> = None;
    let mut gain = 0.0;
    let (mut low, mut high) = (TARGET_GAIN_MIN_DB, TARGET_GAIN_MAX_DB);
    for trial in 0..12 {
        let reading = measure(gain)?;
        if !holds_ceiling(reading, ceiling) {
            return Err(io::Error::other(
                "Cannot target loudness because the limiter ceiling failed or the output clipped",
            ));
        }
        let difference = if let Some(actual) = reading.integrated_lufs {
            let difference = target - actual;
            if best.is_none_or(|(_, loudness)| difference.abs() < (target - loudness).abs()) {
                best = Some((gain, actual));
            }
            if difference.abs() <= 0.10 {
                return Ok(gain);
            }
            difference
        } else {
            20.0
        };
        if difference > 0.0 {
            low = gain;
        } else {
            high = gain;
        }
        if high - low < 0.01 {
            break;
        }
        let estimate = (gain + difference).clamp(TARGET_GAIN_MIN_DB, TARGET_GAIN_MAX_DB);
        // Check the remaining bound before giving up on a slowly responding limiter.
        let next = if trial == 10 {
            if difference > 0.0 {
                high
            } else {
                low
            }
        } else if estimate > high || estimate < low {
            (low + high) * 0.5
        } else {
            estimate
        };
        if (gain - next).abs() < 0.001 {
            break;
        }
        gain = next;
    }
    if let Some((gain, loudness)) = best {
        if (loudness - target).abs() <= TARGET_TOLERANCE_LU {
            return Ok(gain);
        }
        return Err(io::Error::other(format!(
            "Target {target:.2} LUFS is unreachable at {ceiling:.2} dBTP with gain capped at +{TARGET_GAIN_MAX_DB:.0} dB. Best achievable loudness measured was {loudness:.2} LUFS"
        )));
    }
    Err(io::Error::other(format!(
        "Target {target:.2} LUFS is unreachable with gain capped at +{TARGET_GAIN_MAX_DB:.0} dB. No measurable integrated loudness"
    )))
}

struct Mastered {
    render: Render,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    gain_db: f32,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    stages: StageStats,
}

fn master_audio(
    spec: &Spec,
    rate: u32,
    frames: u32,
    encoding: WavEncoding,
    destination: &Path,
    input: impl FnMut() -> io::Result<Frame>,
) -> io::Result<Mastered> {
    spec.validate().map_err(io::Error::other)?;
    let settings = RenderSettings {
        rate,
        frames,
        limiter: spec.limiter,
        encoding,
    };
    let mut prepared = Scratch::new(destination)?;
    let stages = prepare_frames(spec, rate, frames, destination, input, |f| {
        prepared.write_frame(f)
    })?;
    let target = spec.target_lufs();
    let gain_db = if let Some(target) = target {
        target_gain(target, spec.limiter.ceiling_dbtp, |gain| {
            Ok(settings.master(&mut prepared, None, gain)?.levels)
        })?
    } else {
        0.0
    };
    let render = settings.master(&mut prepared, Some(destination), gain_db)?;
    if let Some(target) =
        target.filter(|&target| !target_hit(render.levels, target, spec.limiter.ceiling_dbtp))
    {
        return Err(io::Error::other(format!(
            "Final render did not meet the {target:.2} LUFS target without clipping or exceeding the limiter ceiling"
        )));
    }
    Ok(Mastered {
        render,
        gain_db,
        stages,
    })
}

/// Feeds the mix to a mastering thread while the song is still rendering.
pub(crate) struct Mix {
    blocks: SyncSender<Vec<Frame>>,
    block: Vec<Frame>,
}

impl Mix {
    const BLOCK: usize = 4096;
    const QUEUED_BLOCKS: usize = 32;

    pub(crate) fn write_frame(&mut self, frame: Frame) -> io::Result<()> {
        self.block.push(frame);
        if self.block.len() == Self::BLOCK {
            self.send()?;
        }
        Ok(())
    }

    fn send(&mut self) -> io::Result<()> {
        // The worker leaves once it has every frame, so never offer it an empty block.
        if self.block.is_empty() {
            return Ok(());
        }
        let block = std::mem::replace(&mut self.block, Vec::with_capacity(Self::BLOCK));
        self.blocks
            .send(block)
            .map_err(|_| io::Error::other("Mastering stopped before the mix was finished"))
    }
}

/// Renders the mix with `render` and masters it to `destination` on a second thread.
pub(crate) fn render_project(
    spec: &Spec,
    rate: u32,
    frames: u32,
    encoding: WavEncoding,
    destination: &Path,
    render: impl FnOnce(&mut Mix) -> io::Result<()>,
) -> io::Result<()> {
    std::thread::scope(|scope| {
        let (blocks, queue) = sync_channel::<Vec<Frame>>(Mix::QUEUED_BLOCKS);
        let worker = std::thread::Builder::new()
            .name("leviathan-mastering".into())
            .spawn_scoped(scope, move || {
                let mut block = Vec::new().into_iter();
                let input = || loop {
                    if let Some(frame) = block.next() {
                        return Ok(frame);
                    }
                    block = queue
                        .recv()
                        .map_err(|_| io::Error::from(io::ErrorKind::UnexpectedEof))?
                        .into_iter();
                };
                master_audio(spec, rate, frames, encoding, destination, input)
            })?;
        let mut mix = Mix { blocks, block: Vec::with_capacity(Mix::BLOCK) };
        let rendered = render(&mut mix).and_then(|()| mix.send());
        // Closing the queue ends the worker when the render stopped early.
        drop(mix);
        let mastered = worker
            .join()
            .map_err(|_| io::Error::other("Mastering worker stopped unexpectedly"))?;
        match (rendered, mastered) {
            (Err(error), Err(cause)) if cause.kind() == io::ErrorKind::UnexpectedEof => Err(error),
            (_, Err(error)) | (Err(error), Ok(_)) => Err(error),
            (Ok(()), Ok(mastered)) => mastered
                .render
                .file
                .expect("project master WAV was staged")
                .publish(),
        }
    })
}
