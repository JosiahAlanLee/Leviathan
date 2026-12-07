// SPDX-License-Identifier: BSD-3-Clause
use super::*;
use crate::dynamics::Stereo;
use crate::patchbay::{PatchHost, PreVoiceOverrides};
use crate::sampler::{ExtendedMemory, SampleBank};
use crate::{CaptureSamples, MixTaps, SynthRack};
use leviathan_core::CvFrame;

const RATE: f32 = 48_000.0;
const BASS: usize = 1;
const KICK: usize = 4;

struct Sources(fn(u64) -> [[f32; 2]; NUM_LANES]);

impl PatchHost for Sources {
    fn pre_voice(&self) -> PreVoiceOverrides {
        PreVoiceOverrides::default()
    }

    fn process_frame(
        &self,
        cv: &CvFrame,
        _: f64,
        _: f32,
        lanes: &mut [[f32; 2]; NUM_LANES],
        _: [f32; 2],
        _: &SampleBank,
        _: Option<&dyn ExtendedMemory>,
    ) -> [f32; 2] {
        *lanes = (self.0)(cv.sample_position);
        [0.0; 2]
    }
}

fn rack() -> Box<SynthRack> {
    let mut storage = Box::new_uninit();
    SynthRack::init(&mut storage, RATE);
    // SAFETY: init initialized every field in caller-owned storage.
    let mut rack = unsafe { storage.assume_init() };
    rack.enable_mix_taps(true);
    rack.set_master_send(0.0);
    rack
}

fn render(rack: &mut SynthRack, host: &Sources, frame: u64) -> MixTaps {
    let cv = CvFrame {
        sample_position: frame,
        ..Default::default()
    };
    let samples = CaptureSamples {
        patch_host: Some(host),
        ..Default::default()
    };
    rack.render_session(&cv, &samples, None);
    rack.mix_taps().unwrap()
}

fn bass(frame: u64) -> [f32; 2] {
    let phase = core::f32::consts::TAU * 53.0 * frame as f32 / RATE;
    [0.25 * phase.sin(), 0.25 * phase.cos()]
}

fn keyed_compressor() -> LaneDynamics {
    LaneDynamics {
        compressor: CompressorParams {
            enabled: true,
            threshold_dbfs: -16.0,
            ratio: 4.0,
            knee_db: 0.0,
            attack_ms: 2.0,
            release_ms: 50.0,
            sidechain_hpf_hz: 0.0,
            ..Default::default()
        },
        sidechain_from_lane: Some(KICK as u8),
        ..Default::default()
    }
}

#[test]
fn sidechain_ducks_bass_on_each_muted_kick_and_recovers() {
    const LEAD: u64 = 16;
    const BEAT: u64 = 12_000;
    const HIT: u64 = 1_200;
    const RELEASE: u64 = 2_400;
    let host = Sources(|frame| {
        let mut lanes = [[0.0; 2]; NUM_LANES];
        lanes[BASS] = bass(frame);
        // A controlled kick burst with constant absolute peak makes the
        // expected detector envelope independent of oscillator phase.
        if frame >= LEAD && (frame - LEAD) % BEAT < HIT {
            let kick = if frame % 240 < 120 { 1.0 } else { -1.0 };
            lanes[KICK] = [kick; 2];
        }
        lanes
    });

    let mut dry = rack();
    let mut wet = rack();
    wet.set_lane_audible_mask(crate::ALL_LANES_AUDIBLE & !(1 << KICK));
    wet.set_lane_dynamics(BASS, keyed_compressor());
    wet.reset_voices();
    for frame in 0..LEAD + 3 * BEAT {
        let dry = render(&mut dry, &host, frame);
        let wet = render(&mut wet, &host, frame);
        assert_eq!(wet.lanes[KICK], [0.0; 2]);
        let [l, r] = dry.lanes[BASS];
        let channel = usize::from(l.abs() < r.abs());
        let reduction = -20.0 * (wet.lanes[BASS][channel] / dry.lanes[BASS][channel]).log10();
        assert!((reduction - wet.lane_gain_reduction_db[BASS]).abs() < 0.001);
        if frame < LEAD {
            assert_eq!(reduction, 0.0);
            continue;
        }

        let step = (frame - LEAD) % BEAT;
        let hit = (frame - LEAD) / BEAT + 1;
        if step == 0 {
            assert!(reduction > 0.12, "same-frame onset on hit {hit}");
        }
        if step == HIT - 1 {
            let expected = 12.0 * (1.0 - (-(HIT as f32) / 96.0).exp());
            assert!(
                (reduction - expected).abs() < 0.005,
                "hit {hit}: {reduction}"
            );
            println!("Hit {hit}: {reduction:.3} dB at end of kick");
        }
        if step == HIT + RELEASE - 1 {
            let expected = 12.0 * (-1.0_f32).exp();
            assert!(
                (reduction - expected).abs() < 0.005,
                "hit {hit}: {reduction}"
            );
            println!("Hit {hit}: {reduction:.3} dB after 50 ms release");
        }
        if step == BEAT - 1 {
            assert!(reduction < 0.14, "hit {hit} failed to recover: {reduction}");
            println!("Hit {hit}: {reduction:.3} dB after 225 ms release");
        }
    }
}

#[test]
fn enabled_stages_keep_lane_onsets_sample_aligned() {
    const ONSET: u64 = 64;
    let host = Sources(|frame| {
        let mut lanes = [[0.0; 2]; NUM_LANES];
        if frame == ONSET {
            lanes[BASS] = [0.6, 0.4];
            lanes[KICK] = lanes[BASS];
        }
        lanes
    });
    let mut rack = rack();
    rack.set_lane_dynamics(
        BASS,
        LaneDynamics {
            high_pass: HighPassParams {
                enabled: true,
                slope_db_per_octave: 24,
                ..Default::default()
            },
            width: StereoParams {
                enabled: true,
                width_pct: 125.0,
                bass_mono: true,
                ..Default::default()
            },
            ..keyed_compressor()
        },
    );
    for frame in 0..=ONSET {
        let mix = render(&mut rack, &host, frame);
        for lane in [BASS, KICK] {
            assert_eq!(
                mix.lanes[lane].iter().any(|sample| sample.abs() > 1e-6),
                frame == ONSET
            );
        }
        if frame == ONSET {
            assert!(mix.lane_gain_reduction_db[BASS] > 0.0);
            assert_ne!(mix.lanes[BASS], mix.lanes[KICK]);
        }
    }
}

#[test]
fn unity_width_without_bass_mono_preserves_input_bits() {
    let settings = StereoParams {
        enabled: true,
        ..Default::default()
    };
    let mut width = Stereo::new(settings, RATE);
    for input in [[-0.0, f32::from_bits(17)], [0.3, -0.9], [-1.0, 1.0]] {
        assert_eq!(
            width.process(input).map(f32::to_bits),
            input.map(f32::to_bits)
        );
    }
}

#[test]
fn silent_external_detector_has_no_gain_reduction() {
    let host = Sources(|frame| {
        let mut lanes = [[0.0; 2]; NUM_LANES];
        lanes[BASS] = bass(frame);
        lanes
    });
    let mut dry = rack();
    let mut wet = rack();
    let mut config = keyed_compressor();
    config.compressor.sidechain_hpf_hz = 80.0;
    wet.set_lane_dynamics(BASS, config);
    for frame in 0..512 {
        let dry = render(&mut dry, &host, frame);
        let wet = render(&mut wet, &host, frame);
        assert_eq!(wet.lane_gain_reduction_db[BASS], 0.0);
        assert_eq!(wet.lanes[BASS], dry.lanes[BASS]);
    }
}

#[test]
fn sidechain_from_lane_indices_are_zero_based() {
    let config = |source| LaneDynamics {
        sidechain_from_lane: source,
        ..Default::default()
    };
    assert!(config(Some(0)).is_valid(1));
    assert!(config(Some((NUM_LANES - 1) as u8)).is_valid(0));
    assert!(!config(Some(0)).is_valid(0));
    assert!(!config(Some(NUM_LANES as u8)).is_valid(0));
    assert!(config(None).is_valid(0));
}
