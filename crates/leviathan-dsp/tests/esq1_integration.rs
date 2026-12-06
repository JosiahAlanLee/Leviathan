//! Public rack regressions for the ESQ-1 lane integration. These exercise the
//! actual lane/mixer path rather than a second copy of its synthesis adapter.

use core::cell::RefCell;
use leviathan_core::CvFrame;
use leviathan_dsp::esq1::{DcaRegs, EnvRegs, Esq1Patch, ModSrc, MODE_ENV_RESET, MODE_OSC_RESET};
use leviathan_dsp::{CaptureSamples, CaptureTap, LanePatch, MachineKind, ReleaseTails, SynthRack};

fn on_large_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap();
}

fn held_note() -> CvFrame {
    let mut cv = CvFrame::default();
    cv.gate_v[0] = 10.0;
    cv.velocity_v[0] = 10.0;
    cv
}

fn authored_patch(pan: u8) -> Esq1Patch {
    let mut patch = Esq1Patch::default();
    patch.filt.pan = pan;
    patch.filt.pan_mod_amt = 0;
    patch.filt.glide = 0;
    patch.filt.mode_bits = MODE_ENV_RESET | MODE_OSC_RESET;
    // A held, velocity-sensitive amplitude envelope with a measurable release.
    patch.envs[3] = EnvRegs::new(63, 63, 63, 0, 0, 0, 40, 63, 0, 0);
    assert!(patch.is_valid());
    patch
}

fn rack(patch: Esq1Patch) -> SynthRack {
    let mut rack = SynthRack::new(48_000.0);
    rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::Esq1Hybrid));
    assert!(rack.set_esq1(patch, 1.0));
    rack.reset_master(0.0);
    rack
}

fn lane(rack: &mut SynthRack, cv: &CvFrame, samples: &CaptureSamples<'_>) -> [f32; 2] {
    let (master, lane) = rack.render_session(cv, samples, Some(CaptureTap::Lane(0)));
    assert!(master.0.is_finite() && master.1.is_finite());
    assert!(lane.iter().all(|sample| sample.is_finite()));
    lane
}

#[test]
fn esq1_rack_preserves_authored_stereo_pan_on_lane_and_master() {
    on_large_stack(|| {
        let cv = held_note();
        let samples = CaptureSamples::default();
        for pan in [0, 8, 15] {
            let mut rack = rack(authored_patch(pan));
            let mut lane_energy = [0.0_f32; 2];
            let mut master_energy = [0.0_f32; 2];
            for _ in 0..1024 {
                let (master, lane) = rack.render_session(&cv, &samples, Some(CaptureTap::Lane(0)));
                for channel in 0..2 {
                    assert!(lane[channel].is_finite());
                    lane_energy[channel] += lane[channel].abs();
                }
                master_energy[0] += master.0.abs();
                master_energy[1] += master.1.abs();
                if pan == 8 {
                    assert_eq!(lane[0], lane[1], "authored pan 8 is exact center");
                    assert_eq!(master.0, master.1);
                }
            }
            let sounding = if pan == 15 { 1 } else { 0 };
            assert!(lane_energy[sounding] > 0.1);
            assert!(master_energy[sounding] > 0.1);
            if pan != 8 {
                assert_eq!(lane_energy[1 - sounding], 0.0, "lane pan {pan}");
                assert_eq!(master_energy[1 - sounding], 0.0, "master pan {pan}");
            }
        }
    });
}

#[test]
fn esq1_retired_note_keeps_stereo_and_reset_discards_its_release() {
    on_large_stack(|| {
        let tails = RefCell::new(ReleaseTails::default());
        let spill_samples = CaptureSamples {
            release_tails: Some(&tails),
            ..Default::default()
        };
        let empty_samples = CaptureSamples::default();
        let mut with_tail = rack(authored_patch(0));
        let mut primary_only = rack(authored_patch(0));
        with_tail.set_release_spillover(1);
        let mut cv = held_note();
        for _ in 0..1024 {
            assert_eq!(
                lane(&mut with_tail, &cv, &spill_samples),
                lane(&mut primary_only, &cv, &empty_samples)
            );
        }

        // Spillover resets the primary when it retires the previous voice.
        // Match that fresh primary in the reference. A zero-velocity event is
        // a note-off: without this reset, the reference would correctly emit
        // its own release instead of isolating the replacement primary.
        primary_only.reset_voices();
        // The fresh primary stays silent; any remaining output must come from
        // the host-provided release-tail storage.
        cv.velocity_v[0] = 0.0;
        cv.pitch_v[0] = 1.0;
        cv.retrigger_mask = 1;
        let mut release_energy = 0.0_f32;
        for _ in 0..1024 {
            let actual = lane(&mut with_tail, &cv, &spill_samples);
            assert_eq!(lane(&mut primary_only, &cv, &empty_samples), [0.0; 2]);
            assert_eq!(actual[1], 0.0, "retired left-panned note must stay left");
            release_energy += actual[0].abs();
            cv.retrigger_mask = 0;
        }
        assert!(release_energy > 0.1);

        with_tail.reset_voices();
        cv.gate_v[0] = 0.0;
        for _ in 0..128 {
            assert_eq!(lane(&mut with_tail, &cv, &spill_samples), [0.0; 2]);
        }
    });
}

#[test]
fn esq1_authored_patch_macro_depth_and_performance_survive_rack_reset() {
    on_large_stack(|| {
        let mut patch = authored_patch(3);
        patch.filt.cutoff = 83;
        patch.oscs[0].wave = 2;
        patch.dcas[0] = DcaRegs::new(true, 0, ModSrc::Wheel, 63, ModSrc::Pedal, 63);
        patch.dcas[1] = DcaRegs::new(true, 0, ModSrc::Press, 63, ModSrc::Off, 0);
        patch.dcas[2] = DcaRegs::new(false, 0, ModSrc::Off, 0, ModSrc::Off, 0);
        let performance = [0.2, 0.3, 0.4];
        let mut lane_patch = LanePatch::for_machine(MachineKind::Esq1Hybrid);
        lane_patch.params[0] = 0.67;
        lane_patch.params[1] = 0.41;
        lane_patch.params[6] = 0.37;
        let configure = |rack: &mut SynthRack| {
            rack.set_lane_patch(0, lane_patch);
            assert!(rack.set_esq1(patch, 0.38));
            assert!(rack.set_esq1_performance(performance));
        };
        let mut actual = rack(Esq1Patch::default());
        configure(&mut actual);
        let cv = held_note();
        let samples = CaptureSamples::default();
        for _ in 0..777 {
            lane(&mut actual, &cv, &samples);
        }
        actual.reset_voices();

        // Configure the reference AFTER its reset, so losing configuration in
        // reset_voices cannot make both sides accidentally agree on defaults.
        let mut fresh = rack(Esq1Patch::default());
        fresh.reset_voices();
        configure(&mut fresh);
        let mut energy = 0.0_f32;
        for _ in 0..1024 {
            let actual = lane(&mut actual, &cv, &samples);
            assert_eq!(actual, lane(&mut fresh, &cv, &samples));
            energy += actual[0].abs() + actual[1].abs();
        }
        assert!(
            energy > 0.1,
            "the saved performance sources must drive the authored DCAs"
        );
        assert_eq!(actual.lane_patch(0), lane_patch);
    });
}

#[test]
fn esq1_rack_honors_held_gate_retrigger_and_machine_lock_transitions() {
    on_large_stack(|| {
        let mut retriggered = rack(authored_patch(0));
        let mut continuous = rack(authored_patch(0));
        let samples = CaptureSamples::default();
        let mut cv = held_note();
        for _ in 0..777 {
            assert_eq!(
                lane(&mut retriggered, &cv, &samples),
                lane(&mut continuous, &cv, &samples)
            );
        }
        let mut difference = 0.0_f32;
        for frame in 0..256 {
            let mut triggered = cv;
            triggered.retrigger_mask = u8::from(frame == 0);
            let actual = lane(&mut retriggered, &triggered, &samples);
            let expected = lane(&mut continuous, &cv, &samples);
            difference += (actual[0] - expected[0]).abs();
        }
        assert!(
            difference > 0.1,
            "held gates must not swallow explicit note events"
        );

        // Changing the requested machine during a rest must keep the current
        // ESQ release. The next gate then starts the requested engine cleanly.
        cv.gate_v[0] = 0.0;
        cv.locks[0].machine = MachineKind::DigitalWave as i16;
        let mut release_energy = 0.0_f32;
        for _ in 0..128 {
            let actual = lane(&mut retriggered, &cv, &samples);
            lane(&mut continuous, &cv, &samples);
            assert_eq!(actual[1], 0.0);
            release_energy += actual[0].abs();
        }
        assert!(release_energy > 0.01);
        cv.gate_v[0] = 10.0;
        for _ in 0..512 {
            let actual = lane(&mut retriggered, &cv, &samples);
            assert_eq!(actual, lane(&mut continuous, &cv, &samples));
            assert_eq!(
                actual[0], actual[1],
                "DigitalWave returns to the centered lane path"
            );
        }

        cv.locks[0].machine = MachineKind::Esq1Hybrid as i16;
        cv.retrigger_mask = 1;
        let mut esq_energy = 0.0_f32;
        for _ in 0..512 {
            let actual = lane(&mut retriggered, &cv, &samples);
            assert_eq!(actual, lane(&mut continuous, &cv, &samples));
            assert_eq!(actual[1], 0.0, "returning to ESQ retains its authored pan");
            esq_energy += actual[0].abs();
            cv.retrigger_mask = 0;
        }
        assert!(esq_energy > 0.1);
    });
}
