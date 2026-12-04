// SPDX-License-Identifier: BSD-3-Clause
//! Fixed-gain percussion tours and full-membrane excitation demos.
//!
//! `cargo run --release -p leviathan-dsp --example percussion_demos -- <out-dir>`
//! Writes four 48 kHz Float32 WAVs, exact event schedules, parameters and metrics.
//! Full membrane output is center-left/rim-right; no channel rebalance or normalization.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use leviathan_dsp::beater_impulse::{BeaterPreset, BeaterVoice};
use leviathan_dsp::bessel_membrane::{CompactMembraneVoice, MembranePreset, MembraneVoice};

const RATE: u32 = 48_000;
const OUTPUT_GAIN: f32 = 0.70;
const SEGMENT_FRAMES: usize = 3 * RATE as usize;
const TOUR_HZ: f32 = 110.0;
const TOUR_MIDI: u8 = 45;
const TOUR_BUS: u8 = 0x5A;
const COMPACT_SEED: u32 = 0xC0DE_48A5;
const TOUR_HITS: [(usize, f32); 3] = [(4_800, 0.45), (21_600, 0.75), (38_400, 1.0)];
const COMPACT_FILE: &str = "bessel-compact-six-presets.wav";
const BEATER_FILE: &str = "beater-six-presets.wav";
const COUPLED_FILE: &str = "beater-transient-into-full-bessel.wav";
const FULL_FILE: &str = "full-membrane-with-beater.wav";
const DIRECT_HITS: [(usize, f32); 4] = [
    (6_000, 0.65),
    (102_000, 0.85),
    (198_000, 0.65),
    (294_000, 0.95),
];

struct Section {
    name: String,
    start: usize,
    end: usize,
}

#[derive(Clone, Copy)]
struct Hit {
    frame: usize,
    midi: u8,
    velocity: f32,
    bus: u8,
}

const COUPLED_HITS: [Hit; 11] = [
    Hit {
        frame: 6_000,
        midi: 45,
        velocity: 0.60,
        bus: 0x00,
    },
    Hit {
        frame: 24_000,
        midi: 48,
        velocity: 0.90,
        bus: 0x33,
    },
    Hit {
        frame: 42_000,
        midi: 45,
        velocity: 0.55,
        bus: 0x5A,
    },
    Hit {
        frame: 60_000,
        midi: 52,
        velocity: 1.00,
        bus: 0xA5,
    },
    Hit {
        frame: 78_000,
        midi: 43,
        velocity: 0.65,
        bus: 0xFF,
    },
    Hit {
        frame: 96_000,
        midi: 48,
        velocity: 0.90,
        bus: 0x96,
    },
    Hit {
        frame: 114_000,
        midi: 45,
        velocity: 0.50,
        bus: 0x3C,
    },
    Hit {
        frame: 132_000,
        midi: 40,
        velocity: 1.00,
        bus: 0xC3,
    },
    Hit {
        frame: 150_000,
        midi: 45,
        velocity: 0.70,
        bus: 0x11,
    },
    Hit {
        frame: 168_000,
        midi: 48,
        velocity: 0.85,
        bus: 0x77,
    },
    Hit {
        frame: 186_000,
        midi: 43,
        velocity: 1.00,
        bus: 0x5A,
    },
];

const STARTER_HITS: [Hit; 12] = [
    Hit {
        frame: 24_000,
        midi: 45,
        velocity: 0.60,
        bus: 0x00,
    },
    Hit {
        frame: 42_000,
        midi: 48,
        velocity: 0.90,
        bus: 0x33,
    },
    Hit {
        frame: 60_000,
        midi: 45,
        velocity: 0.55,
        bus: 0x5A,
    },
    Hit {
        frame: 120_000,
        midi: 52,
        velocity: 1.00,
        bus: 0xA5,
    },
    Hit {
        frame: 138_000,
        midi: 43,
        velocity: 0.65,
        bus: 0xFF,
    },
    Hit {
        frame: 156_000,
        midi: 48,
        velocity: 0.90,
        bus: 0x96,
    },
    Hit {
        frame: 216_000,
        midi: 45,
        velocity: 0.50,
        bus: 0x3C,
    },
    Hit {
        frame: 234_000,
        midi: 40,
        velocity: 1.00,
        bus: 0xC3,
    },
    Hit {
        frame: 252_000,
        midi: 45,
        velocity: 0.70,
        bus: 0x11,
    },
    Hit {
        frame: 312_000,
        midi: 48,
        velocity: 0.85,
        bus: 0x77,
    },
    Hit {
        frame: 330_000,
        midi: 43,
        velocity: 1.00,
        bus: 0x5A,
    },
    Hit {
        frame: 348_000,
        midi: 45,
        velocity: 0.65,
        bus: 0xA5,
    },
];

fn midi_hz(midi: u8) -> f32 {
    (440.0_f64 * 2.0_f64.powf((f64::from(midi) - 69.0) / 12.0)) as f32
}

fn note_name(midi: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!(
        "{}{}",
        NAMES[usize::from(midi % 12)],
        i16::from(midi / 12) - 1
    )
}

fn tour_trigger(frame: usize) -> Option<f32> {
    TOUR_HITS
        .iter()
        .find_map(|&(at, velocity)| (frame == at).then_some(velocity))
}

fn event_row(events: &mut String, file: &str, preset: &str, hit: Hit, hz: f32) {
    writeln!(
        events,
        "{file}\t{preset}\t{}\t{:.6}\t{}\t{}\t{hz:.9}\t{:.6}\t0x{:02X}",
        hit.frame,
        hit.frame as f64 / f64::from(RATE),
        hit.midi,
        note_name(hit.midi),
        hit.velocity,
        hit.bus
    )
    .unwrap();
}

fn render_compact(events: &mut String, settings: &mut String) -> (Vec<[f32; 2]>, Vec<Section>) {
    let mut out = Vec::with_capacity(6 * SEGMENT_FRAMES);
    let mut sections = Vec::new();
    for preset in MembranePreset::ALL {
        let start = out.len();
        let p = preset.params();
        writeln!(settings, "{COMPACT_FILE}: {}\n{p:#?}\n", preset.label()).unwrap();
        for (frame, velocity) in TOUR_HITS {
            event_row(
                events,
                COMPACT_FILE,
                preset.label(),
                Hit {
                    frame: start + frame,
                    midi: TOUR_MIDI,
                    velocity,
                    bus: 0,
                },
                TOUR_HZ,
            );
        }
        let mut voice = CompactMembraneVoice::default();
        let mut rng = COMPACT_SEED;
        for frame in 0..SEGMENT_FRAMES {
            let sample =
                voice.step(TOUR_HZ, RATE as f32, tour_trigger(frame), &p, &mut rng) * OUTPUT_GAIN;
            out.push([sample, sample]);
        }
        sections.push(Section {
            name: preset.label().into(),
            start,
            end: out.len(),
        });
    }
    (out, sections)
}

fn render_beater(events: &mut String, settings: &mut String) -> (Vec<[f32; 2]>, Vec<Section>) {
    let mut out = Vec::with_capacity(6 * SEGMENT_FRAMES);
    let mut sections = Vec::new();
    for preset in BeaterPreset::ALL {
        let start = out.len();
        let p = preset.params();
        writeln!(settings, "{BEATER_FILE}: {}\n{p:#?}\n", preset.label()).unwrap();
        for (frame, velocity) in TOUR_HITS {
            event_row(
                events,
                BEATER_FILE,
                preset.label(),
                Hit {
                    frame: start + frame,
                    midi: TOUR_MIDI,
                    velocity,
                    bus: TOUR_BUS,
                },
                TOUR_HZ,
            );
        }
        let mut voice = BeaterVoice::default();
        for frame in 0..SEGMENT_FRAMES {
            let sample = voice.step(
                TOUR_HZ,
                RATE as f32,
                tour_trigger(frame),
                Some(TOUR_BUS),
                &p,
            ) * OUTPUT_GAIN;
            out.push([sample, sample]);
        }
        sections.push(Section {
            name: preset.label().into(),
            start,
            end: out.len(),
        });
    }
    (out, sections)
}

fn render_coupled(
    file: &str,
    hits: &[Hit],
    direct_hits: &[(usize, f32)],
    events: &mut String,
    settings: &mut String,
) -> Vec<[f32; 2]> {
    let beater_preset = BeaterPreset::XorGlitchTick;
    let membrane_preset = MembranePreset::SympatheticResonator;
    let beater_params = beater_preset.params();
    let membrane_params = membrane_preset.params();
    let membrane_hz = midi_hz(43);
    writeln!(settings, "{file}: exciter {}\n{beater_params:#?}\nmembrane {} at {membrane_hz:.9} Hz\n{membrane_params:#?}\n", beater_preset.label(), membrane_preset.label()).unwrap();
    for &hit in hits {
        event_row(events, file, beater_preset.label(), hit, midi_hz(hit.midi));
    }
    event_row(
        events,
        file,
        "Membrane zero-force spatial setup",
        Hit {
            frame: 0,
            midi: 43,
            velocity: 0.0,
            bus: 0,
        },
        membrane_hz,
    );
    for &(frame, velocity) in direct_hits {
        event_row(
            events,
            file,
            "Sympathetic Resonator direct strike",
            Hit {
                frame,
                midi: 43,
                velocity,
                bus: 0,
            },
            membrane_hz,
        );
    }
    let mut beater = BeaterVoice::default();
    let mut membrane = MembraneVoice::default();
    let mut hz = midi_hz(hits[0].midi);
    let mut bus = hits[0].bus;
    let mut next_hit = 0;
    let mut out = Vec::with_capacity(8 * RATE as usize);
    for frame in 0..8 * RATE as usize {
        let trigger = if next_hit < hits.len() && frame == hits[next_hit].frame {
            let hit = hits[next_hit];
            next_hit += 1;
            hz = midi_hz(hit.midi);
            bus = hit.bus;
            Some(hit.velocity)
        } else {
            None
        };
        let (_, transient) = beater.step_pair(hz, RATE as f32, trigger, Some(bus), &beater_params);
        // One zero-velocity initialization contact latches the preset's spatial
        // pickup weights. It adds no strike force. The diagnostic has no later
        // membrane contacts; the main demo adds the explicitly listed contacts.
        let contact = direct_hits
            .iter()
            .find_map(|&(at, velocity)| (frame == at).then_some(velocity))
            .or_else(|| (frame == 0).then_some(0.0));
        let [center, rim] = membrane.step_stereo(
            membrane_hz,
            RATE as f32,
            contact,
            transient,
            &membrane_params,
        );
        out.push([center * OUTPUT_GAIN, rim * OUTPUT_GAIN]);
    }
    out
}

fn write_float_wav(path: &Path, samples: &[[f32; 2]]) -> io::Result<()> {
    if samples.iter().flatten().any(|sample| !sample.is_finite()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "nonfinite DSP output",
        ));
    }
    let frames = u32::try_from(samples.len()).unwrap();
    let data_bytes = frames.checked_mul(8).unwrap();
    let mut out = BufWriter::new(File::create(path)?);
    out.write_all(b"RIFF")?;
    out.write_all(&(48 + data_bytes).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16_u32.to_le_bytes())?;
    out.write_all(&3_u16.to_le_bytes())?; // WAVE_FORMAT_IEEE_FLOAT
    out.write_all(&2_u16.to_le_bytes())?;
    out.write_all(&RATE.to_le_bytes())?;
    out.write_all(&(RATE * 8).to_le_bytes())?;
    out.write_all(&8_u16.to_le_bytes())?;
    out.write_all(&32_u16.to_le_bytes())?;
    out.write_all(b"fact")?;
    out.write_all(&4_u32.to_le_bytes())?;
    out.write_all(&frames.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&data_bytes.to_le_bytes())?;
    for sample in samples.iter().flatten() {
        out.write_all(&sample.to_le_bytes())?;
    }
    out.flush()
}

fn metric_rows(csv: &mut String, file: &str, scope: &str, start: usize, samples: &[[f32; 2]]) {
    for channel in 0..2 {
        let mut sum = 0.0_f64;
        let mut sum_sq = 0.0_f64;
        let mut peak = 0.0_f64;
        let mut nonfinite = 0_u64;
        for frame in samples {
            let value = f64::from(frame[channel]);
            if !value.is_finite() {
                nonfinite += 1;
                continue;
            }
            sum += value;
            sum_sq += value * value;
            peak = peak.max(value.abs());
        }
        let n = samples.len() as f64;
        writeln!(
            csv,
            "{file},{scope},{:.6},{:.6},{},{},{nonfinite},{peak:.12},{:.12},{:.12}",
            start as f64 / f64::from(RATE),
            n / f64::from(RATE),
            if channel == 0 { "L" } else { "R" },
            samples.len(),
            (sum_sq / n).sqrt(),
            sum / n
        )
        .unwrap();
    }
}

fn save_render(
    dir: &Path,
    file: &str,
    samples: &[[f32; 2]],
    sections: &[Section],
    metrics: &mut String,
) -> io::Result<()> {
    write_float_wav(&dir.join(file), samples)?;
    metric_rows(metrics, file, "whole file", 0, samples);
    for section in sections {
        metric_rows(
            metrics,
            file,
            &section.name,
            section.start,
            &samples[section.start..section.end],
        );
    }
    println!(
        "Rendered {file}: {} frames, {:.1} s, fixed gain {OUTPUT_GAIN:.2}",
        samples.len(),
        samples.len() as f64 / f64::from(RATE)
    );
    Ok(())
}

fn main() -> io::Result<()> {
    let dir = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Usage: percussion_demos <out-dir>"))?;
    fs::create_dir_all(&dir)?;
    let mut events = String::from(
        "file\tpreset\tframe\tseconds\tmidi\tnote\thz\tvelocity_0_to_1\tbytebus_word\n",
    );
    let mut settings = String::from("Parameters used directly from the reviewed DSP preset constructors. No tracker macro offsets.\n\n");
    let mut metrics = String::from("file,scope,start_seconds,duration_seconds,channel,frames,nonfinite_samples,peak_abs,rms,dc_mean\n");

    let (samples, sections) = render_compact(&mut events, &mut settings);
    save_render(&dir, COMPACT_FILE, &samples, &sections, &mut metrics)?;
    let (samples, sections) = render_beater(&mut events, &mut settings);
    save_render(&dir, BEATER_FILE, &samples, &sections, &mut metrics)?;
    let samples = render_coupled(
        FULL_FILE,
        &STARTER_HITS,
        &DIRECT_HITS,
        &mut events,
        &mut settings,
    );
    save_render(&dir, FULL_FILE, &samples, &[], &mut metrics)?;
    let samples = render_coupled(COUPLED_FILE, &COUPLED_HITS, &[], &mut events, &mut settings);
    save_render(&dir, COUPLED_FILE, &samples, &[], &mut metrics)?;

    fs::write(dir.join("events.tsv"), events)?;
    fs::write(dir.join("preset-settings.txt"), settings)?;
    fs::write(dir.join("metrics.csv"), metrics)?;
    Ok(())
}
