//! Seven fixed strings per lane. The bridge transfers a fraction of the
//! pluck impulse to coincident partials, without a recursive feedback loop.
use crate::{
    droid_math::exp,
    seance::{sin_cos_turns, sqrt_f32},
};

const UNITS: [usize; 7] = [120, 135, 144, 160, 180, 200, 216];
const MODES: usize = 8;
const REGISTERS: [f32; 3] = [0.5, 1., 2.];
const ROOT: f32 = 146.83238;

// White keys D E F G A B C. Accidentals use the preceding string.
fn string(pitch: f32) -> usize {
    let note = (120.5 + pitch.clamp(-8., 8.) * 12.) as usize;
    [6, 6, 0, 0, 1, 2, 2, 3, 3, 4, 4, 5][note % 12]
}

#[derive(Clone, Copy, Debug, Default)]
struct Mode {
    x: f32,
    y: f32,
    cos: f32,
    sin: f32,
}

#[derive(Clone, Debug, Default)]
struct StringState {
    modes: [Mode; MODES],
    // One-based age. Zero means all modes have decayed to silence.
    age: u32,
}
#[derive(Clone, Debug, Default)]
pub(super) struct Voice {
    strings: [StringState; 7],
    rate: f32,
    registers: [u8; 7],
    last: u8,
}

impl Voice {
    fn pluck(&mut self, index: usize, v: f32, rate: f32, p: &[f32; 8]) {
        let pick = crate::macro_units::prism_pick(p[0]);
        let register = crate::macro_units::prism_register(p[5]);
        let root = ROOT * REGISTERS[register];
        self.rate = rate;
        let life = crate::macro_units::prism_life(p[1]);
        let mut impulse = [0.; MODES];
        for (k, x) in impulse.iter_mut().enumerate() {
            let n = (k + 1) as f32;
            let displacement = sin_cos_turns(n * pick * 0.5).0 / (4. * pick * (1. - pick) * n * n);
            *x = v * displacement;
        }
        self.last = index as u8;
        for (j, s) in self.strings.iter_mut().enumerate() {
            let hz = root * UNITS[j] as f32 / 120.;
            let mut touched = false;
            for (k, m) in s.modes.iter_mut().enumerate() {
                let harmonic = UNITS[j] * (k + 1);
                if harmonic % UNITS[index] != 0 {
                    continue;
                }
                let source = harmonic / UNITS[index];
                if source > MODES {
                    continue;
                }
                let kick = impulse[source - 1] * if j == index { 1. } else { 0.54 * p[3] };
                if kick.abs() < 1e-6 {
                    continue;
                }
                let n = (k + 1) as f32;
                let turns = hz * n * (1. + 0.00012 * p[4] * n * n) / rate;
                if turns >= 0.45 {
                    continue;
                }
                let damping = (1. + (1. - p[2]) * 0.32 * k as f32) * sqrt_f32(hz / root);
                let radius = exp(-damping / (rate * life));
                let (sin, cos) = sin_cos_turns(turns);
                m.sin = sin * radius;
                m.cos = cos * radius;
                m.x = (m.x + kick).clamp(-1.5, 1.5);
                touched = true;
            }
            if touched && (j == index || s.age == 0) {
                s.age = 1;
                self.registers[j] = register as u8;
            }
        }
    }

    pub(super) fn step(
        &mut self,
        pitch: f32,
        rate: f32,
        gate: bool,
        hit: Option<f32>,
        p: &[f32; 8],
    ) -> f32 {
        if let Some(v) = hit {
            if v > 0. {
                self.pluck(string(pitch), v, rate, p);
            }
        }
        let mut sum = 0.;
        for (j, s) in self.strings.iter_mut().enumerate() {
            if s.age == 0 {
                continue;
            }
            let damper = if !gate && j == usize::from(self.last) {
                1. - p[6] * 90. / rate
            } else {
                1.
            };
            let mut alive = false;
            // Bridge pickup response, sampled near 1/8 of the speaking length.
            let pickup = [0.78, 1.94, 3.06, 3.85, 3.96, 3.42, 2.18, 0.64];
            for (m, w) in s.modes.iter_mut().zip(pickup) {
                let x = (m.x * m.cos - m.y * m.sin) * damper;
                let y = (m.y * m.cos + m.x * m.sin) * damper;
                if x.abs() + y.abs() < 0.000003 {
                    m.x = 0.;
                    m.y = 0.;
                    continue;
                }
                alive = true;
                m.x = x;
                m.y = y;
                sum += y * w;
            }
            s.age = s.age.saturating_add(1);
            if !alive {
                *s = Default::default()
            }
        }
        crate::fast_tanh(sum * 0.42 * p[7])
    }

    // Preserve the live energy envelope. Only the phase of visible motion
    // is slowed, so a renderer never has to sample an audio-rate oscillator.
    fn snapshot(&self) -> [[f32; 4]; 7] {
        let mut out = [[0.; 4]; 7];
        for (j, (s, row)) in self.strings.iter().zip(&mut out).enumerate() {
            if s.age == 0 {
                continue;
            }
            let hz = ROOT * REGISTERS[self.registers[j] as usize] * UNITS[j] as f32 / 120.;
            let phase = (s.age - 1) as f32 * (hz / (self.rate * 80.));
            let mut power = 0.;
            for (k, m) in s.modes.iter().enumerate() {
                let e = m.x * m.x + m.y * m.y;
                power += e;
                if k < 3 {
                    row[k + 1] = sqrt_f32(e) * sin_cos_turns(phase * (k + 1) as f32).1;
                }
            }
            row[0] = (sqrt_f32(power) * 1.35).min(1.);
        }
        out
    }
}

impl crate::SynthRack {
    /// Per string: energy and three signed display harmonics. Strongest
    /// audible lane wins independently for each string, before mixer FX.
    pub fn prism_snapshot(&self) -> [[f32; 4]; 7] {
        let mut result = [[0.; 4]; 7];
        for (i, v) in self.voices.iter().enumerate() {
            if self.audible_mask & (1 << i) == 0
                || v.active_machine != Some(crate::MachineKind::PrismHarp)
            {
                continue;
            }
            if let crate::ChipBackend::Prism(h, ..) = &v.cz_chip_voice {
                for (out, row) in result.iter_mut().zip(h.snapshot()) {
                    if row[0] > out[0] {
                        *out = row
                    }
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LanePatch, MachineKind, SynthRack};
    use leviathan_core::CvFrame;

    #[test]
    fn tuning_is_independent_of_sample_rate_and_folds_octaves() {
        for (i, note) in [50, 52, 53, 55, 57, 59, 60].into_iter().enumerate() {
            for octave in [-2, 0, 1, 3] {
                assert_eq!(string((note + 12 * octave - 60) as f32 / 12.), i);
            }
        }
        let mut p = MachineKind::PrismHarp.spec().default_params();
        p[3] = 0.;
        for rate in [44100., 48000., 96000.] {
            let mut h = Voice::default();
            h.pluck(4, 1., rate, &p);
            let mut cycles = 0;
            let mut old = 0.;
            for _ in 0..rate as usize {
                let sample = h.step(0., rate, false, None, &p);
                assert!(sample.is_finite() && sample.abs() <= 1.);
                let y = h.strings[4].modes[0].y;
                if old <= 0. && y > 0. {
                    cycles += 1
                }
                old = y;
            }
            assert!((219..=221).contains(&cycles));
            assert_eq!(h.snapshot()[0], [0.; 4]);
        }
    }
    #[test]
    fn pluck_location_bridge_polyphony_and_release() {
        let mut p = MachineKind::PrismHarp.spec().default_params();
        let mut h = Voice::default();
        p[0] = 0.5;
        h.pluck(0, 0.8, 48000., &p);
        let a = h.snapshot();
        assert_eq!(a[0][2], 0.);
        assert!(a[4][0] > 0.01 && a[4][2].abs() > 0.001);
        assert_eq!(a[1], [0.; 4]);
        p[0] = 0.1;
        h.pluck(1, 0.9, 48000., &p);
        assert!(h.snapshot()[1][2].abs() > 0.1);
        p[6] = 1.;
        for _ in 0..12000 {
            h.step(0., 48000., false, None, &p);
        }
        assert!(h.snapshot()[0][0] > 0.2);
        assert_eq!(h.snapshot()[1], [0.; 4]);
    }
    #[test]
    fn machine_lock_rings_through_rests_and_mute_hides_motion() {
        let mut rack = SynthRack::new(48000.);
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::KickDrum));
        let mut cv = CvFrame {
            run_v: 10.,
            ..Default::default()
        };
        cv.locks[0].machine = MachineKind::PrismHarp as i16;
        cv.gate_v[0] = 10.;
        cv.velocity_v[0] = 8.;
        cv.pitch_v[0] = -10. / 12.;
        rack.render_stereo(&cv);
        cv.gate_v[0] = 0.;
        cv.locks[0] = Default::default();
        for _ in 0..500 {
            rack.render_stereo(&cv);
        }
        let ringing = rack.prism_snapshot();
        assert!(ringing[0][0] > 0.5);
        rack.set_lane_audible_mask(0);
        assert_eq!(rack.prism_snapshot(), [[0.; 4]; 7]);
        rack.set_lane_audible_mask(1);
        assert_eq!(rack.prism_snapshot(), ringing);
        cv.gate_v[0] = 10.;
        rack.render_stereo(&cv);
        assert_eq!(rack.prism_snapshot(), [[0.; 4]; 7]);
    }

    #[test]
    fn patched_gate_plays_an_empty_lane_without_a_velocity_source() {
        use crate::patchbay::{PatchHost, PreVoiceOverrides};
        struct Gate;
        impl PatchHost for Gate {
            fn pre_voice(&self) -> PreVoiceOverrides {
                let mut pre = PreVoiceOverrides::default();
                pre.gate_override[0] = Some(true);
                pre.pitch_add_voct[0] = -3. / 12.;
                pre
            }
            fn process_frame(
                &self,
                _: &CvFrame,
                _: f64,
                _: f32,
                _: &mut [[f32; 2]; crate::NUM_LANES],
                _: [f32; 2],
                _: &crate::sampler::SampleBank,
                _: Option<&dyn crate::sampler::ExtendedMemory>,
            ) -> [f32; 2] {
                [0.; 2]
            }
        }
        let mut rack = SynthRack::new(48000.);
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::PrismHarp));
        let cv = CvFrame {
            run_v: 10.,
            ..Default::default()
        };
        let inputs = crate::CaptureSamples {
            patch_host: Some(&Gate),
            ..Default::default()
        };
        let mut peak = 0f32;
        for _ in 0..256 {
            let (_, out) = rack.render_session(&cv, &inputs, Some(crate::CaptureTap::Lane(0)));
            peak = peak.max(out[0].abs());
        }
        assert!(peak > 0.01);
        assert!(rack.prism_snapshot()[4][0] > 0.5);
    }
}
