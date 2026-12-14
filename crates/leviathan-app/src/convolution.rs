// SPDX-License-Identifier: BSD-3-Clause
//! Prepare on the editor/export thread. The callback only swaps retained
//! kernels and advances its private, preallocated frequency delay line.
use crate::capture::{Take, MAX_CAPTURE_FRAMES};
use leviathan_dsp::convolution::{self as fir, Bin, Frame, BINS, BLOCK, SIZE};
use std::{cell::RefCell, sync::Arc};

pub fn valid(ir: &Take) -> bool {
    (8_000..=192_000).contains(&ir.rate)
        && ir.frames.len() <= (ir.rate as usize * 3).min(MAX_CAPTURE_FRAMES)
        && ir.frames.iter().any(|s| *s != [0; 2])
}

pub struct Kernel {
    roots: Vec<Frame>,
    bins: Vec<Bin>,
}

// Windowed sinc with a rate-dependent cutoff. The same interpolation weights
// and gain apply to both channels, including one-sided impulses.
fn resample(ir: &Take, rate: u32) -> Vec<Frame> {
    let ratio = ir.rate as f64 / rate as f64;
    let cutoff = (1. / ratio).min(1.);
    let count = (ir.frames.len() as u64 * u64::from(rate)).div_ceil(u64::from(ir.rate)) as usize;
    let radius = (12. / cutoff).ceil() as isize;
    let mut result = Vec::with_capacity(count);
    let mut energy = [0_f64; 2];
    for i in 0..count {
        let pos = i as f64 * ratio;
        let mut frame = [0_f64; 2];
        if rate == ir.rate {
            frame = ir.frames[i].map(f64::from);
        } else {
            let centre = pos.floor() as isize;
            for j in (centre - radius + 1).max(0)..=(centre + radius).min(ir.frames.len() as isize - 1) {
                let t = (pos - j as f64) * std::f64::consts::PI;
                let x = t * cutoff;
                let sinc = if x.abs() < 1e-10 { 1. } else { x.sin() / x };
                let weight = sinc * 0.5 * (1. + (t / radius as f64).cos());
                for c in 0..2 { frame[c] += weight * f64::from(ir.frames[j as usize][c]); }
            }
        }
        for c in 0..2 { energy[c] += frame[c] * frame[c]; }
        result.push(frame.map(|v| v as f32));
    }
    let gain = 1. / energy[0].max(energy[1]).sqrt().max(1.) as f32;
    for s in &mut result { *s = s.map(|x| x * gain); }
    result
}

pub fn prepare(ir: Option<&Take>, rate: u32) -> Option<Arc<Kernel>> {
    let ir = ir.filter(|ir| valid(ir))?;
    let roots: Vec<_> = (0..BLOCK).map(|i| {
        let t = std::f64::consts::TAU * i as f64 / SIZE as f64;
        [t.cos() as f32, t.sin() as f32]
    }).collect();
    let samples = resample(ir, rate);
    let mut bins = Vec::with_capacity(samples.len().div_ceil(BLOCK) * BINS);
    let mut work = vec![[0.; 4]; SIZE];
    for chunk in samples.chunks(BLOCK) {
        work.fill([0.; 4]);
        for (bin, sample) in work.iter_mut().zip(chunk) { bin[..2].copy_from_slice(sample); }
        fir::transform(&mut work, &roots, false);
        bins.extend_from_slice(&work[..BINS]);
    }
    Some(Arc::new(Kernel { roots, bins }))
}

struct Memory {
    cursor: fir::Cursor,
    scratch: Vec<Bin>,
    output: Vec<Frame>,
    history: Vec<Bin>,
}

pub struct Return {
    kernel: Option<Arc<Kernel>>,
    memory: RefCell<Memory>,
}

impl Return {
    pub fn new(rate: u32) -> Self {
        let blocks = (rate as usize * 3).div_ceil(BLOCK);
        Self {
            kernel: None,
            memory: RefCell::new(Memory {
                cursor: Default::default(),
                scratch: vec![[0.; 4]; SIZE * 2],
                output: vec![[0.; 2]; SIZE],
                history: vec![[0.; 4]; blocks * BINS],
            }),
        }
    }

    pub fn install(&mut self, kernel: Option<Arc<Kernel>>) {
        self.kernel = kernel;
        self.memory.get_mut().cursor = Default::default();
    }

    pub fn host(&self) -> Option<&dyn fir::Host> {
        self.kernel.as_ref().map(|_| self as &dyn fir::Host)
    }
}

impl fir::Host for Return {
    fn process(&self, input: Frame, epoch: u64) -> Frame {
        let Some(k) = &self.kernel else { return [0.; 2]; };
        let Memory { cursor, scratch, output, history } = &mut *self.memory.borrow_mut();
        cursor.step(input, epoch, &k.bins, &k.roots, fir::Buffers { scratch, output, history })
    }
}

fn load(path: &str) -> Result<Arc<Take>, String> {
    let wav = crate::wav::ClipWav::open(std::path::Path::new(path.trim()))?;
    let rate = wav.rate;
    if !(8_000..=192_000).contains(&rate) || wav.frames > MAX_CAPTURE_FRAMES.min(rate as usize * 3) {
        return Err("IR must be 8–192 kHz, at most 3 seconds and 192,000 frames".into());
    }
    let samples = wav.decode()?;
    let peak = samples.iter().flatten().fold(0_f32, |p, x| p.max(x.abs()));
    if peak == 0. { return Err("The impulse is silent".into()); }
    let frames = samples.into_iter().map(|s| s.map(|x| (x / peak * 32767.).round() as i16)).collect();
    Take::new(rate, frames).ok_or_else(|| "Invalid impulse".into())
}

fn room(ms: u32, pre_ms: u32) -> Arc<Take> {
    let mut seed = ms ^ 191;
    let mut frames = vec![[0; 2]; ms as usize * 48];
    for (n, frame) in frames.iter_mut().skip(pre_ms as usize * 48).enumerate() {
        let gain = (-6.3 * n as f32 / (ms * 48) as f32).exp();
        for sample in frame {
            seed = leviathan_core::lowbias32(seed.wrapping_add(0x9e37_79b9));
            *sample = (gain * (seed as i16) as f32).round() as i16;
        }
    }
    Take::new(48000, frames).unwrap()
}

#[derive(Default)]
pub struct Editor {
    path: String,
    error: String,
}

impl Editor {
    pub fn draw(&mut self, ui: &mut eframe::egui::Ui, ir: &mut Option<Arc<Take>>) {
        ui.strong("Convolution return");
        ui.small("Mono or stereo WAV · embedded PCM16 · 3 s / 192,000 frames max · wet delay 512 samples");
        ui.horizontal_wrapped(|ui| {
            for (name, ms, pre) in [("Small", 540, 9), ("Cavern", 950, 22), ("Tube", 1400, 28), ("Void", 2950, 54)] {
                if ui.button(name).clicked() {
                    *ir = Some(room(ms, pre));
                    self.error.clear();
                }
            }
            if let Some(sample) = ir {
                ui.label(format!("{:.3} s · {} Hz", sample.frames.len() as f64 / sample.rate as f64, sample.rate));
                if ui.button("Clear IR").clicked() { *ir = None; self.error.clear(); }
            } else { ui.label("No IR loaded"); }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("IR WAV path");
            ui.text_edit_singleline(&mut self.path);
            if ui.button("Load IR").clicked() {
                match load(&self.path) {
                    Ok(sample) => { *ir = Some(sample); self.error.clear(); }
                    Err(msg) => self.error = msg,
                }
            }
        });
        if !self.error.is_empty() { ui.colored_label(ui.visuals().error_fg_color, &self.error); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernels_keep_relative_channel_gain_and_clear_old_overlap() {
        let impulse = Take::new(48000, vec![[2000, -1000]; 1]).unwrap();
        let mut host = Return::new(48000);
        assert!(host.host().is_none());
        host.install(prepare(Some(&impulse), 48000));
        let wet = host.host().unwrap();
        for i in 0..BLOCK {
            assert_eq!(wet.process([1., if i == 0 { 1. } else { 0. }], 0), [0.; 2]);
        }
        let x = wet.process([0.; 2], 0);
        assert!((x[0] - 1.).abs() < 1e-5 && (x[1] + 0.5).abs() < 1e-5);
        host.install(prepare(Some(&room(540, 9)), 48000));
        for _ in 0..BLOCK * 3 {
            assert_eq!(host.host().unwrap().process([0.; 2], 0), [0.; 2]);
        }
        host.install(None);
        assert!(host.host().is_none());
    }

    #[test]
    fn resampling_preserves_duration_and_stereo_energy_ratio() {
        let mut frames = vec![[0; 2]; 4800];
        frames[2400] = [12000, -3000];
        let ir = Take::new(48000, frames).unwrap();
        for rate in [44100, 48000, 96000, 192000] {
            let samples = resample(&ir, rate);
            assert_eq!(samples.len(), rate as usize / 10);
            let mut energy = [0.; 2];
            for s in samples {
                for ch in 0..2 { energy[ch] += s[ch] * s[ch]; }
            }
            assert!((energy[0] - 1.).abs() < 1e-5);
            assert!((energy[1] - 0.0625).abs() < 1e-5);
        }
        assert!(!valid(&Take::new(48000, vec![[1; 2]; 144001]).unwrap()));
        assert!(!valid(&Take::new(48000, vec![[0; 2]; 10]).unwrap()));
    }

    #[test]
    fn mono_wav_is_duplicated_and_silence_is_rejected() {
        let path = std::env::temp_dir().join(format!("leviathan-ir-{}.wav", std::process::id()));
        for value in [0., 0.5] {
            let mut writer = crate::wav::WavWriter::<_, 1>::new(
                Vec::new(), crate::wav::WavEncoding::Pcm16, 48000, 2).unwrap();
            writer.write_frame([value]).unwrap();
            writer.write_frame([0.]).unwrap();
            std::fs::write(&path, writer.finish().unwrap()).unwrap();
            let result = load(path.to_str().unwrap());
            if value == 0. { assert!(result.is_err()); }
            else { assert_eq!(result.unwrap().frames, [[32767; 2], [0; 2]]); }
        }
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn rack_live_and_stem_paths_agree_with_a_long_stereo_response() {
        std::thread::Builder::new().stack_size(32 << 20).spawn(|| {
            use leviathan_dsp::{SynthRack, StereoDelay, CaptureSamples, buses};
            let kernel = prepare(Some(&room(2950, 54)), 48000);
            let render = |stems: bool| {
                let mut rack = SynthRack::new(48000.);
                let mut host = Return::new(48000);
                host.install(kernel.clone());
                let samples = CaptureSamples { convolution: host.host(), ..Default::default() };
                let mut s = buses::Settings { enabled: true, ..Default::default() };
                s.routes[0] = 3;
                s.ir_sends[2] = 0.3;
                s.strips[buses::IR].solo = true;
                rack.set_mix_buses(s);
                let mut delays = std::array::from_fn(|_| StereoDelay::new(48000.));
                let mut cv = leviathan_core::CvFrame { bpm: 120., run_v: 10., ..Default::default() };
                cv.velocity_v[0] = 10.;
                let mut frames = Vec::new();
                for n in 0..12000 {
                    cv.sample_position = n;
                    cv.gate_v[0] = if n < 2400 { 10. } else { 0. };
                    let master = if stems {
                        rack.render_session_with_echo_stems_and_morph(&cv, &samples,
                            &mut [[0.; 2]; 8], &mut delays, &mut [], None).0
                    } else {
                        rack.render_session(&cv, &samples, None).0
                    };
                    let wet = rack.bus_outputs().1[buses::IR];
                    frames.push((master, wet));
                }
                frames
            };
            let live = render(false);
            assert!(live == render(true));
            assert!(live[..BLOCK].iter().all(|(_, wet)| *wet == [0.; 2]));
            assert!(live[4000..].iter().any(|(master, wet)| master.0.abs() > 1e-6 && wet[1].abs() > 1e-6));
        }).unwrap().join().unwrap();
    }
}
