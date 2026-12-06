//! Render the production Pd processing graphs through hvcc's generated C++ and
//! compare them with the native processors using exactly the same input PCM.
//! These are static-parameter, 48 kHz scalar-runtime comparisons of EQ, Drive,
//! BEND and echo, plus authored-note comparisons for the classic Droid lanes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use leviathan_dsp::drive::{Drive, Mode, Oversampling, Params as DriveParams};
use leviathan_dsp::eq::{EqProcessor, EqSettings};
use leviathan_dsp::{echo, BenderParams, SpoonBenderBus};

use super::{invoke_hvcc, locate_hvcc, processing, space, NodeId, PdPatch};

const RATE: f32 = 48_000.0;
const BLOCK: usize = 64;
const FRAMES: usize = 98_304;

struct Toolchain {
    hvcc: PathBuf,
    cxx: PathBuf,
}

impl Toolchain {
    fn available() -> Option<Self> {
        let required =
            std::env::var_os("LEVIATHAN_REQUIRE_HEAVY_TESTS").is_some_and(|value| value != "0");
        let hvcc = locate_hvcc(None);
        let candidates = std::env::var_os("CXX").map_or_else(
            || {
                vec![
                    PathBuf::from("g++"),
                    PathBuf::from("clang++"),
                    PathBuf::from("c++"),
                ]
            },
            |compiler| vec![PathBuf::from(compiler)],
        );
        let cxx = candidates.into_iter().find(|compiler| {
            Command::new(compiler)
                .arg("--version")
                .output()
                .is_ok_and(|output| output.status.success())
        });
        match (hvcc, cxx) {
            (Some(hvcc), Some(cxx)) => Some(Self { hvcc, cxx }),
            (hvcc, cxx) => {
                let reason = format!(
                    "Heavy PCM parity requires hvcc and a C++ compiler: hvcc={}, C++={}. \
                     Set LEVIATHAN_HVCC and CXX to executable paths.",
                    hvcc.is_some(),
                    cxx.is_some(),
                );
                assert!(!required, "{reason}");
                eprintln!("SKIPPED: {reason}");
                None
            }
        }
    }
}

struct Artifacts {
    path: PathBuf,
}

impl Artifacts {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::var_os("LEVIATHAN_HEAVY_ARTIFACT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("leviathan-heavy-parity"));
        fs::create_dir_all(&base).expect("create Heavy parity artifact directory");
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("{label}-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self { path },
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create Heavy parity case directory: {error}"),
            }
        }
    }
}

impl Drop for Artifacts {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "Heavy parity reproduction files retained at {}",
                self.path.display()
            );
        } else {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[derive(Clone, Copy)]
enum Processor {
    Eq(EqSettings),
    Drive(DriveParams),
    Space {
        params: BenderParams,
        level: f32,
    },
    Echo {
        params: echo::Params,
        drive: DriveParams,
        seconds: f32,
    },
    Return {
        bender: BenderParams,
        params: echo::Params,
        drive: DriveParams,
    },
}

struct Case {
    name: String,
    processor: Processor,
    exact: bool,
}

impl Case {
    fn eq(name: impl Into<String>, settings: EqSettings) -> Self {
        Self {
            name: name.into(),
            processor: Processor::Eq(settings),
            exact: !settings.enabled,
        }
    }

    fn drive(name: impl Into<String>, params: DriveParams) -> Self {
        Self {
            name: name.into(),
            processor: Processor::Drive(params),
            exact: params.mix == 0.0,
        }
    }

    fn space(name: impl Into<String>, params: BenderParams, level: f32) -> Self {
        Self {
            name: name.into(),
            processor: Processor::Space { params, level },
            exact: false,
        }
    }

    fn echo(
        name: impl Into<String>,
        params: echo::Params,
        drive: DriveParams,
        seconds: f32,
    ) -> Self {
        Self {
            name: name.into(),
            processor: Processor::Echo {
                params,
                drive,
                seconds,
            },
            exact: false,
        }
    }

    fn return_bus(
        name: impl Into<String>,
        bender: BenderParams,
        params: echo::Params,
        drive: DriveParams,
    ) -> Self {
        assert_eq!(params.esp, leviathan_dsp::esp::Mode::Off);
        assert_eq!(params.sync, echo::Sync::Free);
        Self {
            name: name.into(),
            processor: Processor::Return {
                bender,
                params,
                drive,
            },
            exact: false,
        }
    }

    fn native(&self, input: &[[f32; 2]]) -> Vec<[f32; 2]> {
        match self.processor {
            Processor::Eq(settings) => {
                let mut processor = EqProcessor::default();
                input
                    .iter()
                    .map(|&frame| processor.process(frame, settings, RATE))
                    .collect()
            }
            Processor::Drive(params) => {
                let mut processor = Drive::default();
                input
                    .iter()
                    .map(|&frame| processor.process(frame, params, RATE))
                    .collect()
            }
            Processor::Space { params, level } => {
                let mut processor = SpoonBenderBus::new(RATE);
                processor.set_params(params);
                input
                    .iter()
                    .map(|&frame| processor.process(frame).map(|sample| sample * level))
                    .collect()
            }
            Processor::Echo {
                params,
                drive,
                seconds,
            } => {
                let mut processor = echo::Echo::new(RATE);
                processor.drive_settings = drive;
                let mut storage = vec![[0.0; 2]; echo::capacity(RATE)];
                input
                    .iter()
                    .map(|&frame| processor.process(frame, &mut storage, params, seconds))
                    .collect()
            }
            Processor::Return {
                bender,
                params,
                drive,
            } => {
                let mut echo = echo::Echo::new(RATE);
                echo.drive_settings = drive;
                let mut storage = vec![[0.0; 2]; echo::capacity(RATE)];
                let mut space = SpoonBenderBus::new(RATE);
                space.set_params(bender);
                let space_gain = params.space_mix * params.space_level;
                let seconds = params.free_seconds();
                // Match MasterBus::process's floating-point, free-time return
                // routing. The reference uses the native stateful processors;
                // the implementation under test is production build_return.
                input
                    .iter()
                    .map(|&frame| {
                        if params.echo_mix == 0.0 {
                            let wet = space.process(frame);
                            if space_gain == 1.0 {
                                wet
                            } else {
                                wet.map(|sample| sample * space_gain)
                            }
                        } else {
                            let echo_wet = echo.process(frame, &mut storage, params, seconds);
                            let space_input = core::array::from_fn(|channel| {
                                frame[channel] * (1.0 - params.echo_mix)
                                    + echo_wet[channel] * params.echo_mix
                            });
                            let space_wet = space.process(space_input);
                            core::array::from_fn(|channel| {
                                echo_wet[channel] * params.echo_mix * (1.0 - params.space_mix)
                                    + space_wet[channel] * space_gain
                            })
                        }
                    })
                    .collect()
            }
        }
    }

    fn build(&self, patch: &mut PdPatch, input: [NodeId; 2], row: i32) -> [NodeId; 2] {
        match self.processor {
            Processor::Eq(settings) => processing::build_eq(patch, 100, row, input, settings, RATE),
            Processor::Drive(params) => {
                processing::build_drive(patch, 100, row, input, params, RATE)
            }
            Processor::Space { params, level } => {
                let output =
                    space::build_space(patch, input, params, RATE, &self.name.replace('-', "_"));
                output.map(|signal| {
                    let trimmed = patch.obj(1200, row, &format!("*~ {level:.9e}"));
                    patch.connect(signal, 0, trimmed, 0);
                    trimmed
                })
            }
            Processor::Echo {
                params,
                drive,
                seconds,
            } => space::build_echo(
                patch,
                input,
                params,
                drive,
                seconds,
                RATE,
                &self.name.replace('-', "_"),
            ),
            Processor::Return {
                bender,
                params,
                drive,
            } => space::build_return(
                patch,
                input,
                bender,
                params,
                drive,
                params.free_seconds(),
                RATE,
            ),
        }
    }
}

/// The first impulses deliberately straddle 64-frame block boundaries. Distinct
/// stereo signals expose channel sharing, and the final silence exposes tails.
fn input_pcm() -> Vec<[f32; 2]> {
    let mut seed = 0x18c5_7a21_u32;
    (0..FRAMES)
        .map(|frame| {
            let sine = |hz: f32| (core::f32::consts::TAU * hz * frame as f32 / RATE).sin();
            match frame {
                0 => [0.75, -0.5],
                63 => [-0.25, 0.0],
                64 => [0.0, 0.375],
                65 => [0.125, -0.125],
                0..=8191 => [0.0; 2],
                8192..=32767 => {
                    let amplitude = if frame < 16384 { 0.08 } else { 0.38 };
                    [amplitude * sine(997.0), amplitude * sine(1433.0)]
                }
                32768..=49151 => core::array::from_fn(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    ((seed >> 8) as f32 / 16_777_216.0 - 0.5) * 1.2
                }),
                49152..=65535 => [0.23, -0.41],
                65536..=81919 => [0.35 * sine(5000.0), 0.21 * sine(1000.0)],
                _ => [0.0; 2],
            }
        })
        .collect()
}

fn write_pcm(path: &Path, frames: &[[f32; 2]]) {
    let bytes: Vec<_> = frames
        .iter()
        .flatten()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    fs::write(path, bytes).expect("write stereo float32 reference PCM");
}

fn render(
    toolchain: &Toolchain,
    artifacts: &Artifacts,
    cases: &[Case],
    input: &[[f32; 2]],
) -> Vec<f32> {
    assert!(!cases.is_empty());
    assert_eq!(input.len() % BLOCK, 0);
    let namespace = "nr_processing_parity";
    let mut patch = PdPatch::new(1600, 1200);
    let adc = patch.obj(20, 20, "adc~ 1 2");
    let channels = [patch.obj(20, 50, "*~ 1"), patch.obj(80, 50, "*~ 1")];
    for (channel, node) in channels.into_iter().enumerate() {
        patch.connect(adc, channel, node, 0);
    }
    let outputs: Vec<_> = cases
        .iter()
        .enumerate()
        .map(|(index, case)| case.build(&mut patch, channels, 100 + index as i32 * 150))
        .collect();
    let output_channels = cases.len() * 2;
    let ports = (1..=output_channels)
        .map(|port| port.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let dac = patch.obj(1200, 100, &format!("dac~ {ports}"));
    for (case, channels) in outputs.into_iter().enumerate() {
        for (channel, node) in channels.into_iter().enumerate() {
            patch.connect(node, 0, dac, case * 2 + channel);
        }
    }
    let pd = artifacts.path.join("processing.pd");
    fs::write(&pd, patch.finish()).expect("write production processing patch");
    render_patch(toolchain, artifacts, namespace, &pd, input, output_channels)
}

fn render_patch(
    toolchain: &Toolchain,
    artifacts: &Artifacts,
    namespace: &str,
    pd: &Path,
    input: &[[f32; 2]],
    output_channels: usize,
) -> Vec<f32> {
    let generated = artifacts.path.join("heavy");
    invoke_hvcc(&toolchain.hvcc, pd, namespace, &generated)
        .expect("compile parity Pd with hvcc");

    let c_dir = generated.join("c");
    let harness = artifacts.path.join("render.cpp");
    fs::write(&harness, cpp_harness(namespace, output_channels)).expect("write C++ PCM renderer");
    let executable = artifacts.path.join(if cfg!(windows) {
        "render.exe"
    } else {
        "render"
    });
    let mut sources: Vec<_> = fs::read_dir(&c_dir)
        .expect("read generated C directory")
        .map(|entry| entry.expect("read generated C file").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext == "c" || ext == "cpp")
        })
        .collect();
    sources.sort();
    assert!(!sources.is_empty(), "hvcc emitted no C/C++ source files");
    let output = Command::new(&toolchain.cxx)
        .args([
            "-std=c++17",
            "-O2",
            "-ffp-contract=off",
            "-fno-fast-math",
            "-DHV_SIMD_NONE=1",
            "-I",
        ])
        .arg(&c_dir)
        .args(&sources)
        .arg(&harness)
        .arg("-lm")
        .arg("-o")
        .arg(&executable)
        .output()
        .expect("launch C++ compiler for Heavy PCM renderer");
    assert!(
        output.status.success(),
        "C++ compiler failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let input_path = artifacts.path.join("input.f32");
    let output_path = artifacts.path.join("output.f32");
    write_pcm(&input_path, input);
    let output = Command::new(&executable)
        .arg(&input_path)
        .arg(&output_path)
        .output()
        .expect("launch generated Heavy PCM renderer");
    assert!(
        output.status.success(),
        "Heavy PCM renderer failed ({:?}): {}\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = fs::read(output_path).expect("read Heavy output PCM");
    assert_eq!(
        bytes.len(),
        input.len() * output_channels * 4,
        "Heavy output frame count"
    );
    bytes
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
        .collect()
}

fn cpp_harness(namespace: &str, output_channels: usize) -> String {
    format!(
        r#"#include "Heavy_{namespace}.h"
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <vector>

int main(int argc, char** argv) {{
  if (argc != 3) return 10;
  FILE* input = std::fopen(argv[1], "rb");
  if (!input) return 11;
  std::vector<float> pcm;
  unsigned char bytes[4];
  std::size_t count;
  while ((count = std::fread(bytes, 1, 4, input)) == 4) {{
    const std::uint32_t bits = std::uint32_t(bytes[0]) | (std::uint32_t(bytes[1]) << 8)
        | (std::uint32_t(bytes[2]) << 16) | (std::uint32_t(bytes[3]) << 24);
    float sample;
    std::memcpy(&sample, &bits, 4);
    pcm.push_back(sample);
  }}
  const bool read_error = std::ferror(input) != 0;
  std::fclose(input);
  if (read_error || count != 0 || pcm.empty() || pcm.size() % 128 != 0) return 12;
  HeavyContextInterface* wrong_rate = hv_{namespace}_new(44100.0);
  if (wrong_rate) {{ hv_delete(wrong_rate); return 19; }}
  wrong_rate = hv_{namespace}_new_with_options(44100.0, 256, 256, 0);
  if (wrong_rate) {{ hv_delete(wrong_rate); return 20; }}
  HeavyContextInterface* ctx = hv_{namespace}_new_with_options(48000.0, 256, 256, 0);
  if (!ctx) return 13;
  if (hv_getNumInputChannels(ctx) != 2 || hv_getNumOutputChannels(ctx) != {output_channels}
      || hv_getSampleRate(ctx) != 48000.0) {{ hv_delete(ctx); return 13; }}
  FILE* output = std::fopen(argv[2], "wb");
  if (!output) {{ hv_delete(ctx); return 14; }}
  std::vector<float> rendered(64 * {output_channels});
  for (std::size_t offset = 0; offset < pcm.size(); offset += 128) {{
    if (hv_processInlineInterleaved(ctx, pcm.data() + offset, rendered.data(), 64) != 64) {{
      std::fclose(output); hv_delete(ctx); return 18;
    }}
    for (float sample : rendered) {{
      if (!std::isfinite(sample)) {{ std::fclose(output); hv_delete(ctx); return 15; }}
      std::uint32_t bits;
      std::memcpy(&bits, &sample, 4);
      const unsigned char encoded[4] = {{static_cast<unsigned char>(bits), static_cast<unsigned char>(bits >> 8),
          static_cast<unsigned char>(bits >> 16), static_cast<unsigned char>(bits >> 24)}};
      if (std::fwrite(encoded, 1, 4, output) != 4) {{ std::fclose(output); hv_delete(ctx); return 16; }}
    }}
  }}
  hv_delete(ctx);
  return std::fclose(output) == 0 ? 0 : 17;
}}
"#
    )
}

fn compare_case(
    artifacts: &Artifacts,
    name: &str,
    require_exact: bool,
    expected: &[[f32; 2]],
    actual: &[[f32; 2]],
) -> bool {
    assert_eq!(expected.len(), actual.len());
    let mut max_error = 0.0_f64;
    let mut error_power = 0.0_f64;
    let mut reference_power = 0.0_f64;
    let mut worst_frame = 0;
    let mut exact = true;
    for (frame, (native, heavy)) in expected.iter().zip(actual).enumerate() {
        for channel in 0..2 {
            assert!(
                native[channel].is_finite() && heavy[channel].is_finite(),
                "{name} frame {frame}: nonfinite PCM"
            );
            exact &= native[channel].to_bits() == heavy[channel].to_bits();
            let error = f64::from(heavy[channel]) - f64::from(native[channel]);
            if error.abs() > max_error {
                max_error = error.abs();
                worst_frame = frame;
            }
            error_power += error * error;
            reference_power += f64::from(native[channel]).powi(2);
        }
    }
    let relative_rms = (error_power / reference_power.max(1e-24)).sqrt();
    eprintln!("Heavy PCM {name}: max_abs={max_error:.8e}, relative_rms={relative_rms:.8e}, worst_frame={worst_frame}, bit_exact={exact}");
    // These bounds permit float evaluation-order differences, not a changed
    // transfer function, missing oversampling, added delay, or altered gain.
    let passed = if require_exact {
        exact
    } else {
        max_error <= 2e-4 && relative_rms <= 1e-4
    };
    if !passed {
        write_pcm(
            &artifacts.path.join(format!("{name}-native.f32")),
            expected,
        );
        write_pcm(
            &artifacts.path.join(format!("{name}-heavy.f32")),
            actual,
        );
    }
    passed
}

fn run_cases(toolchain: &Toolchain, label: &str, cases: &[Case]) {
    run_cases_with_input(toolchain, label, cases, &input_pcm());
}

fn run_cases_with_input(toolchain: &Toolchain, label: &str, cases: &[Case], input: &[[f32; 2]]) {
    let artifacts = Artifacts::new(label);
    let rendered = render(toolchain, &artifacts, cases, input);
    let channels = cases.len() * 2;
    let mut failed = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        let actual: Vec<_> = rendered
            .chunks_exact(channels)
            .map(|frame| [frame[index * 2], frame[index * 2 + 1]])
            .collect();
        let native = case.native(input);
        if case.name == "space-clipped-trim" {
            let peak = native
                .iter()
                .flatten()
                .copied()
                .map(f32::abs)
                .fold(0.0, f32::max);
            assert!(
                peak > 1.5,
                "Space trim fixture must exercise tank clipping before 2x trim, got {peak}"
            );
        }
        if !compare_case(&artifacts, &case.name, case.exact, &native, &actual) {
            failed.push(case.name.as_str());
        }
    }
    assert!(failed.is_empty(), "Heavy PCM differs from native for {failed:?}; limits: max_abs<=2e-4 and relative_rms<=1e-4, bit-exact bypass. Individual metrics above; reproduction files at {}", artifacts.path.display());
}

#[test]
fn heavy_eq_pcm_matches_native_bands_and_steep_cuts() {
    let Some(toolchain) = Toolchain::available() else {
        return;
    };
    let mut cases = vec![Case::eq("eq-bypass", EqSettings::default())];
    for index in 0..6 {
        let mut settings = EqSettings {
            enabled: true,
            ..EqSettings::default()
        };
        settings
            .bands
            .iter_mut()
            .for_each(|band| band.enabled = false);
        let band = &mut settings.bands[index];
        band.enabled = true;
        band.hz = [170.0, 220.0, 730.0, 3100.0, 6200.0, 8800.0][index];
        band.gain_db = [0.0, 9.0, -12.0, 15.0, -9.0, 0.0][index];
        band.q = 1.3;
        cases.push(Case::eq(format!("eq-band-{index}"), settings));
        if index == 0 || index == 5 {
            settings.bands[index].steep = true;
            cases.push(Case::eq(format!("eq-band-{index}-steep"), settings));
        }
    }
    let mut all = EqSettings {
        enabled: true,
        ..EqSettings::default()
    };
    for (index, band) in all.bands.iter_mut().enumerate() {
        band.enabled = true;
        band.gain_db = [0.0, 4.0, -6.0, 8.0, -4.0, 0.0][index];
        band.steep = index == 0 || index == 5;
    }
    cases.push(Case::eq("eq-all-bands", all));
    // At a quarter of the sample rate, the peak section has zero first-order
    // coefficients but live second-order state. Zero products must not cause
    // hvcc to prune that state or an adjacent shelf.
    let mut quarter_rate = EqSettings {
        enabled: true,
        ..EqSettings::default()
    };
    quarter_rate
        .bands
        .iter_mut()
        .for_each(|band| band.enabled = false);
    quarter_rate.bands[1].enabled = true;
    quarter_rate.bands[1].gain_db = 6.0;
    quarter_rate.bands[2].enabled = true;
    quarter_rate.bands[2].hz = RATE * 0.25;
    quarter_rate.bands[2].gain_db = 12.0;
    quarter_rate.bands[2].q = 0.9;
    cases.push(Case::eq("eq-quarter-rate-and-shelf", quarter_rate));
    run_cases(&toolchain, "eq", &cases);
}

#[test]
fn heavy_drive_pcm_matches_native_modes_oversampling_and_mix() {
    let Some(toolchain) = Toolchain::available() else {
        return;
    };
    for (label, oversampling) in [
        ("x1", Oversampling::X1),
        ("x2", Oversampling::X2),
        ("x4", Oversampling::X4),
    ] {
        let mut cases = Vec::new();
        for (name, mode) in [
            ("tape", Mode::Tape),
            ("tube", Mode::Tube),
            ("diode", Mode::Diode),
            ("fold", Mode::Fold),
            ("crush", Mode::Crush),
        ] {
            cases.push(Case::drive(
                format!("{name}-{label}"),
                DriveParams {
                    mode,
                    oversampling,
                    drive_db: if mode == Mode::Crush { 26.0 } else { 18.0 },
                    mix: 1.0,
                    tone: 0.37,
                    bias: 0.3,
                    output_db: -3.0,
                    ..DriveParams::default()
                },
            ));
        }
        cases.push(Case::drive(
            format!("dry-wet-{label}"),
            DriveParams {
                mode: Mode::Diode,
                oversampling,
                drive_db: 24.0,
                mix: 0.35,
                tone: 1.0,
                ..DriveParams::default()
            },
        ));
        cases.push(Case::drive(
            format!("auto-gain-{label}"),
            DriveParams {
                mode: Mode::Tube,
                oversampling,
                drive_db: 24.0,
                mix: 1.0,
                auto_gain: true,
                tone: 0.6,
                output_db: -6.0,
                ..DriveParams::default()
            },
        ));
        if oversampling == Oversampling::X1 {
            for drive_db in [0.0, 36.0] {
                cases.push(Case::drive(
                    format!("crush-{drive_db:.0}db"),
                    DriveParams {
                        mode: Mode::Crush,
                        drive_db,
                        oversampling,
                        mix: 1.0,
                        tone: 1.0,
                        ..DriveParams::default()
                    },
                ));
            }
        }
        run_cases(&toolchain, &format!("drive-{label}"), &cases);
    }
}

#[test]
fn heavy_disabled_processors_preserve_pcm_with_dormant_settings() {
    let Some(toolchain) = Toolchain::available() else {
        return;
    };
    let mut eq = EqSettings::default();
    for band in &mut eq.bands {
        band.enabled = true;
        band.steep = true;
        band.gain_db = 24.0;
        band.q = 8.0;
    }
    let cases = [
        Case::eq("disabled-eq", eq),
        Case::drive(
            "zero-mix-drive",
            DriveParams {
                mode: Mode::Tube,
                drive_db: 36.0,
                bias: -0.8,
                tone: 0.0,
                output_db: 24.0,
                auto_gain: true,
                oversampling: Oversampling::X4,
                ..DriveParams::default()
            },
        ),
    ];
    run_cases(&toolchain, "bypass", &cases);
}

#[test]
fn heavy_space_pcm_matches_native_shift_feedback_freeze_and_trim() {
    let Some(toolchain) = Toolchain::available() else {
        return;
    };
    let cases = [
        Case::space("space-default", BenderParams::default(), 1.0),
        Case::space(
            "space-shift-up",
            BenderParams {
                shift_norm: 0.58,
                ..BenderParams::default()
            },
            1.0,
        ),
        Case::space(
            "space-shift-down",
            BenderParams {
                shift_norm: 0.42,
                ..BenderParams::default()
            },
            1.0,
        ),
        Case::space(
            "space-long-tail",
            BenderParams {
                feedback: 0.94,
                decay: 0.86,
                ..BenderParams::default()
            },
            1.0,
        ),
        Case::space(
            "space-freeze",
            BenderParams {
                freeze: true,
                ..BenderParams::default()
            },
            1.0,
        ),
        Case::space("space-muted", BenderParams::default(), 0.0),
        Case::space(
            "space-clipped-trim",
            BenderParams {
                feedback: 1.0,
                decay: 1.0,
                ..BenderParams::default()
            },
            2.0,
        ),
    ];
    run_cases(&toolchain, "space", &cases);
}

#[test]
fn heavy_space_pcm_matches_native_late_excitation_and_quiet_restart() {
    let Some(toolchain) = Toolchain::available() else {
        return;
    };
    let mut input = vec![[0.0; 2]; 262_144];
    for start in [4096, 224_000] {
        for frame in 0..2048 {
            let tone = (core::f32::consts::TAU * 997.0 * frame as f32 / RATE).sin() * 0.3;
            input[start + frame] = [tone, -0.4 * tone];
        }
    }
    let cases = [
        Case::space(
            "space-quiet-restart",
            BenderParams {
                shift_norm: 0.58,
                ..BenderParams::default()
            },
            1.0,
        ),
        Case::space(
            "space-delayed-freeze",
            BenderParams {
                freeze: true,
                ..BenderParams::default()
            },
            1.0,
        ),
    ];
    run_cases_with_input(&toolchain, "space-restart", &cases, &input);
}

#[test]
fn heavy_echo_pcm_matches_native_delay_feedback_shift_and_drive() {
    let Some(toolchain) = Toolchain::available() else {
        return;
    };
    let dry_drive = DriveParams::default();
    let cases = [
        Case::echo(
            "echo-short",
            echo::Params {
                feedback: 0.0,
                ..echo::Params::default()
            },
            dry_drive,
            0.001,
        ),
        Case::echo(
            "echo-fractional",
            echo::Params {
                feedback: 0.64,
                spread: 0.35,
                tone: 0.22,
                ..echo::Params::default()
            },
            dry_drive,
            0.04303,
        ),
        Case::echo(
            "echo-shift-loop",
            echo::Params {
                feedback: 0.55,
                shift_hz: 17.0,
                tone: 0.9,
                ..echo::Params::default()
            },
            dry_drive,
            0.025,
        ),
        Case::echo(
            "echo-shift-return",
            echo::Params {
                feedback: 0.4,
                shift_hz: -13.0,
                shift_in_loop: false,
                ..echo::Params::default()
            },
            dry_drive,
            0.025,
        ),
        Case::echo(
            "echo-tube",
            echo::Params {
                feedback: 0.7,
                ..echo::Params::default()
            },
            DriveParams {
                mode: Mode::Tube,
                drive_db: 18.0,
                mix: 0.7,
                tone: 1.0,
                oversampling: Oversampling::X4,
                ..DriveParams::default()
            },
            0.037,
        ),
        Case::echo(
            "echo-crush",
            echo::Params {
                feedback: 0.6,
                ..echo::Params::default()
            },
            DriveParams {
                mode: Mode::Crush,
                drive_db: 26.0,
                mix: 1.0,
                tone: 1.0,
                oversampling: Oversampling::X1,
                ..DriveParams::default()
            },
            0.037,
        ),
    ];
    run_cases(&toolchain, "echo", &cases);
}

#[test]
fn heavy_composed_return_pcm_matches_native_routing_mix_and_trim() {
    let Some(toolchain) = Toolchain::available() else {
        return;
    };
    let bender = BenderParams::default();
    let dry_drive = DriveParams::default();
    let params = echo::Params {
        time: 0.42,
        feedback: 0.55,
        tone: 0.3,
        spread: 0.4,
        ..echo::Params::default()
    };
    let cases = [
        Case::return_bus("return-space-only", bender, params, dry_drive),
        Case::return_bus(
            "return-echo-only",
            bender,
            echo::Params {
                echo_mix: 1.0,
                space_mix: 0.0,
                space_level: 2.0,
                ..params
            },
            dry_drive,
        ),
        Case::return_bus(
            "return-all-echo-through-space",
            bender,
            echo::Params {
                echo_mix: 1.0,
                space_mix: 1.0,
                ..params
            },
            dry_drive,
        ),
        Case::return_bus(
            "return-blended",
            BenderParams {
                shift_norm: 0.47,
                ..bender
            },
            echo::Params {
                echo_mix: 0.35,
                space_mix: 0.6,
                space_level: 1.7,
                ..params
            },
            dry_drive,
        ),
        Case::return_bus(
            "return-space-muted-echo-kept",
            bender,
            echo::Params {
                echo_mix: 0.65,
                space_mix: 0.4,
                space_level: 0.0,
                ..params
            },
            dry_drive,
        ),
        Case::return_bus(
            "return-muted",
            bender,
            echo::Params {
                echo_mix: 0.55,
                space_mix: 1.0,
                space_level: 0.0,
                ..params
            },
            dry_drive,
        ),
        Case::return_bus(
            "return-driven-trim",
            BenderParams {
                feedback: 0.84,
                decay: 0.75,
                shift_norm: 0.53,
                ..bender
            },
            echo::Params {
                echo_mix: 0.5,
                space_mix: 0.65,
                space_level: 2.0,
                feedback: 0.7,
                ..params
            },
            DriveParams {
                mode: Mode::Tube,
                drive_db: 18.0,
                mix: 0.7,
                tone: 1.0,
                oversampling: Oversampling::X4,
                ..dry_drive
            },
        ),
    ];
    run_cases(&toolchain, "composed-return", &cases);
}

#[test]
fn heavy_generated_cpp_rejects_unsupported_execution_flags() {
    let Some(toolchain) = Toolchain::available() else {
        return;
    };
    let artifacts = Artifacts::new("compile-contract");
    let namespace = "nr_contract_parity";
    let mut patch = PdPatch::new(400, 200);
    let input = patch.obj(20, 20, "adc~ 1 2");
    let output = patch.obj(20, 100, "dac~ 1 2");
    patch.connect(input, 0, output, 0);
    patch.connect(input, 1, output, 1);
    let pd = artifacts.path.join("contract.pd");
    fs::write(&pd, patch.finish()).expect("write compilation contract fixture");
    let generated = artifacts.path.join("heavy");
    invoke_hvcc(&toolchain.hvcc, &pd, namespace, &generated)
        .expect("compile contract fixture with hvcc");
    let c_dir = generated.join("c");
    let source = c_dir.join(format!("Heavy_{namespace}.cpp"));
    let compile = |label: &str, flags: &[&str]| {
        Command::new(&toolchain.cxx)
            .args(["-std=c++17", "-O2", "-I"])
            .arg(&c_dir)
            .args(flags)
            .arg("-c")
            .arg(&source)
            .arg("-o")
            .arg(artifacts.path.join(format!("{label}.o")))
            .output()
            .expect("launch C++ compiler for execution contract check")
    };
    let supported = compile("supported", &["-DHV_SIMD_NONE=1", "-ffp-contract=off"]);
    assert!(
        supported.status.success(),
        "supported scalar execution must compile: {}",
        String::from_utf8_lossy(&supported.stderr)
    );
    for (label, flags, diagnostic) in [
        (
            "non-scalar",
            &["-DHV_SIMD_NONE=0", "-ffp-contract=off"][..],
            "Leviathan processing requires -DHV_SIMD_NONE=1",
        ),
        (
            "fast-math",
            &["-DHV_SIMD_NONE=1", "-ffast-math"][..],
            "Leviathan processing requires -fno-fast-math -ffp-contract=off",
        ),
    ] {
        let rejected = compile(label, flags);
        let stderr = String::from_utf8_lossy(&rejected.stderr);
        assert!(
            !rejected.status.success(),
            "unsupported {label} execution unexpectedly compiled"
        );
        assert!(
            stderr.contains(diagnostic),
            "{label} must fail with its execution-contract diagnostic: {stderr}"
        );
    }
}

#[test]
fn heavy_droid_stage1_pcm_matches_native_authored_notes() {
    let Some(toolchain) = Toolchain::available() else {
        return;
    };
    let (project, names) = droid_fixture(2);
    let artifacts = Artifacts::new("droid-stage1");
    let failed = compare_droid_fixture(&toolchain, &artifacts, &project, &names, false);
    assert!(
        failed.is_empty(),
        "Heavy Droid PCM exceeded parity limits for {failed:?}"
    );
}

#[test]
fn heavy_droid_stage1_pcm_matches_native_note_timing() {
    let Some(toolchain) = Toolchain::available() else {
        return;
    };
    let mut failed = Vec::new();
    let scenarios = [
        ("120-off-grid", 120.0, 0.67, true),
        ("133-straight", 133.0, 0.5, false),
        ("133-swung", 133.0, 0.67, false),
    ];
    let artifacts = scenarios.map(|(label, ..)| Artifacts::new(label));
    for ((label, bpm, swing, ratchets), artifacts) in scenarios.into_iter().zip(&artifacts) {
        let (mut project, names) = droid_fixture(1);
        project.bpm = bpm;
        project.patterns[0].swing = swing;
        if ratchets {
            for rows in &mut project.patterns[0].lanes[..names.len()] {
                rows[1].micro_offset = -5;
                rows[1].retrig = 3;
                rows[3].micro_offset = 7;
            }
        }
        let names: Vec<_> = names.iter().map(|name| format!("{name}-{label}")).collect();
        failed.extend(compare_droid_fixture(
            &toolchain,
            artifacts,
            &project,
            &names,
            bpm == 133.0,
        ));
    }
    assert!(
        failed.is_empty(),
        "Heavy Droid timing PCM exceeded parity limits for {failed:?}"
    );
}

fn droid_fixture(sequence_count: usize) -> (crate::project::Project, Vec<String>) {
    use leviathan_core::{NoteCell, Pattern, PlaybackRate};
    use leviathan_dsp::{LanePatch, MachineKind};

    let machines = [
        MachineKind::DroidFoldedPhase,
        MachineKind::DroidFm,
        MachineKind::DroidInharmonic,
        MachineKind::DroidPhaseFeedback,
    ];
    let mut project = super::tests::sample_project();
    project.bpm = 120.0;
    project.instruments.heavy_calibration = true;
    project.instruments.note_gates.enabled = true;
    project.patterns = vec![Pattern {
        length: 12,
        rate: PlaybackRate::OneX,
        ..Pattern::default()
    }];
    let sequences = [
        (
            "low-high",
            [12, 127, 57],
            [
                [0.14, 0.22, 0.06, 0.11, 0.18, 0.12, 0.35, 0.61],
                [0.89, 0.83, 0.31, 0.41, 0.92, 0.81, 0.93, 0.78],
                [0.29, 0.43, 0.13, 0.04, 0.53, 0.25, 0.46, 0.53],
            ],
        ),
        (
            "high-low",
            [127, 0, 84],
            [
                [0.85, 0.91, 0.15, 0.35, 0.87, 0.77, 0.83, 0.91],
                [0.08, 0.09, 0.25, 0.29, 0.21, 0.06, 0.19, 0.43],
                [0.63, 0.57, 0.04, 0.06, 0.73, 0.65, 0.62, 0.72],
            ],
        ),
    ];
    let names = (0..machines.len() * sequence_count)
        .map(|lane| {
            let machine = machines[lane % machines.len()];
            let (label, notes, params) = sequences[lane / machines.len()];
            project.lane_patches[lane] = LanePatch::for_machine(machine);
            // Full gate on the first row makes the next row steal a sounding
            // note. The last two gates fall before the end of their row.
            for (index, row) in [0, 1, 3].into_iter().enumerate() {
                let mut cell = NoteCell {
                    active: true,
                    midi: notes[index],
                    velocity: [113, 71, 97][index],
                    gate_fraction: [1.0, 0.61, 0.38][index],
                    ..NoteCell::default()
                };
                cell.lock.mask = 0xff;
                cell.lock.values = params[index];
                project.patterns[0].lanes[lane][row] = cell;
            }
            format!("{}-{label}", machine.slug())
        })
        .collect();
    (project, names)
}

fn compare_droid_fixture(
    toolchain: &Toolchain,
    artifacts: &Artifacts,
    project: &crate::project::Project,
    names: &[String],
    measure_loops: bool,
) -> Vec<String> {
    use leviathan_core::{EngineConfig, LaunchTarget, SongPlayer, NUM_LANES};
    use leviathan_dsp::LaneChannel;
    use std::sync::atomic::AtomicU32;

    let target = LaunchTarget::Pattern(0);
    let timeline = super::extract_timeline(project, false, target, &AtomicU32::new(0));
    if measure_loops && project.patterns[0].swing == 0.5 {
        assert!(
            timeline.lanes[0]
                .iter()
                .any(|event| event.sub_delay_ms > 0.0 && event.sub_delay_ms < 0.05),
            "the fractional tick needs a delay shorter than the legacy 0.05 ms cutoff"
        );
    }
    let mut patch = PdPatch::new(1000, 500);
    let load = patch.obj(20, 20, "loadbang");
    let start = patch.msg(20, 45, "1");
    let metro = patch.obj(20, 70, &format!("metro {:.6}", timeline.tick_ms));
    let tick = patch.obj(20, 100, "f 0");
    let advance = patch.obj(80, 100, "+ 1");
    let send = patch.obj(20, 130, "s nr_tick");
    patch.connect(load, 0, start, 0);
    patch.connect(start, 0, metro, 0);
    patch.connect(metro, 0, tick, 0);
    patch.connect(tick, 0, advance, 0);
    patch.connect(advance, 0, tick, 1);
    // Deliver only the first pass of the authored events. A separate output
    // below observes the wrapped tick used by a looping score.
    patch.connect(tick, 0, send, 0);
    let output_channels = names.len() + usize::from(measure_loops);
    let ports = (1..=output_channels)
        .map(|port| port.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let dac = patch.obj(240, 170, &format!("dac~ {ports}"));
    if measure_loops {
        let wrap = patch.obj(20, 155, &format!("mod {}", timeline.loop_ticks));
        let start_tick = patch.obj(20, 180, "== 0");
        let loop_marker = patch.obj(20, 205, "sig~ 0");
        patch.connect(tick, 0, wrap, 0);
        patch.connect(wrap, 0, start_tick, 0);
        patch.connect(start_tick, 0, loop_marker, 0);
        patch.connect(loop_marker, 0, dac, names.len());
    }

    let adc = patch.obj(240, 20, "adc~ 1 2");
    let kit = super::kit_slot_profiles(project);
    for lane in 0..names.len() {
        let stem = super::lane_patch_name(lane, project.lane_patches[lane].machine);
        let (pd, _) =
            super::build_lane_abstraction(project, lane, &timeline.lanes[lane], &kit, &[0.0; 4]);
        fs::write(artifacts.path.join(format!("{stem}.pd")), pd).unwrap();
        let voice = patch.obj(160 + 100 * lane as i32, 70, &stem);
        // Silence keeps both input ports live for the PCM harness.
        let output = patch.obj(160 + 100 * lane as i32, 110, "+~");
        patch.connect(voice, 0, output, 0);
        patch.connect(adc, lane % 2, output, 1);
        patch.connect(output, 0, dac, lane);
    }
    let pd = artifacts.path.join("droid.pd");
    fs::write(&pd, patch.finish()).unwrap();
    let frames = (timeline.loop_beats * 60.0 * f64::from(RATE) / project.bpm).ceil() as usize;
    let check_off_grid_steal = project.patterns[0].lanes[0][1].retrig > 1;
    let tick_frames = (timeline.tick_ms * f64::from(RATE) / 1000.0).round() as usize;
    let render_frames = if measure_loops {
        3 * frames + BLOCK
    } else {
        frames
    };
    let padded_frames = render_frames.next_multiple_of(BLOCK);
    let heavy = render_patch(
        toolchain,
        artifacts,
        "nr_droid_parity",
        &pd,
        &vec![[0.0; 2]; padded_frames],
        output_channels,
    );

    let mut rack = crate::boxed_rack(RATE);
    project.load_sample_bank(&mut rack.sample_bank);
    rack.set_lane_patches(project.lane_patches);
    rack.set_note_release_lanes(project.instruments.note_gates.release_lanes());
    rack.set_lane_channels(
        [LaneChannel {
            level: 1.0,
            pan: -1.0,
            delay_send: 0.0,
            fx_send: 0.0,
        }; NUM_LANES],
    );
    rack.reset_voices();
    let mut player = SongPlayer::new(EngineConfig {
        bpm: project.bpm,
        sample_rate: f64::from(RATE),
        ..EngineConfig::default()
    });
    player.evaluator.set_retrigger_held_notes(true);
    player.launch(target, project.patterns.len());
    player.evaluator.playing = true;
    let mut native: Vec<_> = names.iter().map(|_| Vec::with_capacity(frames)).collect();
    let mut stems = [[0.0; 2]; NUM_LANES];
    let mut native_loops = Vec::new();
    let mut was_held = false;
    let mut off_grid_steal = None;
    for frame in 0..render_frames {
        let (cv, boundary) = player.step_sample(&project.patterns);
        if boundary {
            native_loops.push(frame);
        }
        if frame < frames {
            let held = cv.gate_v[0] > 2.5;
            if check_off_grid_steal
                && held
                && was_held
                && cv.retrigger_mask & 1 != 0
                && frame % tick_frames != 0
                && stems[0][0] != 0.0
            {
                off_grid_steal = Some(frame);
            }
            was_held = held;
            rack.render_stereo_with_stems(&cv, &mut stems);
            for lane in 0..names.len() {
                native[lane].push([stems[lane][0] / 0.45; 2]);
            }
        }
    }
    if check_off_grid_steal {
        assert_eq!(
            timeline.lanes[0].len(),
            5,
            "three ratchet hits plus two notes"
        );
        assert!(timeline.lanes[0]
            .iter()
            .any(|event| event.sub_delay_ms > 0.0));
        eprintln!(
            "Heavy Droid off-grid held-note steal at sample {}",
            off_grid_steal.expect("off-grid retrigger should steal a sounding note")
        );
    }
    if measure_loops {
        let mut previous = 0.0;
        let heavy_loops: Vec<_> = heavy
            .chunks_exact(output_channels)
            .enumerate()
            .filter_map(|(frame, channels)| {
                let current = channels[names.len()];
                let started = current > previous;
                previous = current;
                started.then_some(frame)
            })
            .collect();
        assert_eq!(native_loops.len(), 4);
        assert_eq!(heavy_loops.len(), native_loops.len());
        eprintln!("Heavy Droid loop starts at {} BPM and swing {}: native={native_loops:?}, Heavy={heavy_loops:?}",
            project.bpm, project.patterns[0].swing);
    }
    let mut failed = Vec::new();
    for (lane, name) in names.iter().enumerate() {
        let actual: Vec<_> = heavy
            .chunks_exact(output_channels)
            .take(frames)
            .map(|frame| [frame[lane]; 2])
            .collect();
        if !compare_case(artifacts, name, false, &native[lane], &actual) {
            failed.push(name.clone());
        }
    }
    failed
}
