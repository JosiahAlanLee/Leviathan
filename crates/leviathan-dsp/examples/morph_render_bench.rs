//! Six-voice morph cost comparison, including the host's optical fast path.
//! Run: cargo run --release -p leviathan-dsp --example morph_render_bench
use std::hint::black_box;
use std::time::Instant;
use leviathan_core::{CvFrame, NUM_LANES};
use leviathan_core::control::ControlTarget;
use leviathan_core::morph::{MorphBank, MorphEntry};
use leviathan_core::morph_compiled::{CompiledMorph, MorphInput, MorphLookup};
use leviathan_dsp::{CaptureSamples, SynthRack, LanePatch, MachineKind};
use leviathan_dsp::control::*;

#[cfg(target_os = "linux")]
#[repr(C)]
struct Timespec { secs: i64, nanos: i64 }
#[cfg(target_os = "linux")]
unsafe extern "C" { fn clock_gettime(clock: i32, time: *mut Timespec) -> i32; }
#[cfg(target_os = "linux")]
fn cpu_ns() -> u64 {
    let mut time = Timespec { secs: 0, nanos: 0 };
    // Linux CLOCK_THREAD_CPUTIME_ID; excludes time descheduled by the host.
    assert_eq!(unsafe { clock_gettime(3, &mut time) }, 0);
    time.secs as u64 * 1_000_000_000 + time.nanos as u64
}
#[cfg(not(target_os = "linux"))]
fn cpu_ns() -> u64 { 0 }

fn main() {
    std::thread::Builder::new().stack_size(16 * 1024 * 1024).spawn(|| {
        for run in 0..3 {
            // Alternate order to avoid a sustained warming/throttling trend.
            let modes = if run % 2 == 0 { [0, 1, 2, 3] } else { [3, 2, 1, 0] };
            for mode in modes {
                let mut rack = SynthRack::new(48_000.0);
                let machines = [MachineKind::OtisTranswave, MachineKind::FourOpFm,
                    MachineKind::WestCoastLpg, MachineKind::ElectroPerc,
                    MachineKind::Fs77FormantFm, MachineKind::VastTriple,
                    MachineKind::SubBass, MachineKind::AcidLead];
                let patches = machines.map(LanePatch::for_machine);
                rack.set_lane_patches(patches);
                let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
                if mode >= 2 {
                    bank.snapshots[1].entries[0] = MorphEntry {
                        target: ControlTarget::Mixer { lane: 0, parameter: MIXER_LEVEL },
                        value: leviathan_dsp::DEFAULT_LANE_CHANNELS[0].level, depth: 1.0,
                    };
                }
                if mode == 3 {
                    for index in 0..32 {
                        let lane = (index / 8) as u8;
                        let parameter = index % 8;
                        bank.snapshots[1].entries[index] = MorphEntry {
                            target: ControlTarget::Voice { lane,
                                parameter: VOICE_MACRO_BASE + parameter as u16 },
                            value: patches[lane as usize].params[parameter], depth: 1.0,
                        };
                    }
                }
                let bank = black_box(CompiledMorph::new(&bank));
                let mut cv = CvFrame { bpm: 120.0, run_v: 10.0,
                    gate_v: [10.0; NUM_LANES], velocity_v: [8.0; NUM_LANES],
                    ..Default::default() };
                for lane in 0..NUM_LANES { cv.pitch_v[lane] = lane as f32 / 12.0; }
                let samples = CaptureSamples::default();
                let mut checksum = 0.0_f64;
                let mut step = |frame: u64| {
                    cv.sample_position = frame;
                    cv.beat = frame as f64 / 24_000.0;
                    cv.retrigger_mask = if frame % 6_000 == 0 { 63 } else { 0 };
                    let morph: MorphInput<'_> = if mode != 0 && bank.has_active_targets() {
                        Some((&bank, 0.5))
                    } else { None };
                    let out = rack.render_session_with_morph(black_box(&cv), &samples, None, morph).0;
                    if bank.affects(ControlTarget::Optical { parameter: 0 }) {
                        black_box(resolve_optical_params(Default::default(), &cv.controls, Some(&bank), 0.5));
                    }
                    checksum += out.0 as f64 + out.1 as f64;
                };
                for frame in 0..8_192 { step(frame); }
                let cpu = cpu_ns();
                let wall = Instant::now();
                for frame in 8_192..104_192 { step(frame); }
                let elapsed = wall.elapsed().as_secs_f64();
                let cpu = cpu_ns() - cpu;
                let label = ["no-bank", "empty-bank", "one-neutral-target", "32-neutral-targets"][mode];
                println!("morph run={} mode={} frames=96000 cpu_ns_per_frame={:.3} wall_ns_per_frame={:.3} cpu_fraction_realtime={:.4} checksum={:.9}",
                    run + 1, label, cpu as f64 / 96_000.0, elapsed * 1e9 / 96_000.0,
                    cpu as f64 / 2.0e9, checksum);
            }
        }
    }).unwrap().join().unwrap();
}
