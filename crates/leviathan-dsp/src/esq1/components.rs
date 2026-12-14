//! Independent Patch Studio stages. No voice allocation or implicit note gate.
use super::*;
use crate::bytebus_lab::SchmittGate;

#[derive(Default)]
pub(crate) struct Components {
    voice: Esq1Voice,
    right: Cem3379Filter,
    edge: SchmittGate,
}

fn volts(input: Option<f32>) -> f32 {
    finite_or(input.unwrap_or_default(), 0.0)
}

impl Components {
    pub fn bank(&mut self, patch: &Esq1Patch, sources: [u8; 2], cv: [Option<f32>; 4], sr: f32) -> [f32; 4] {
        let v = &mut self.voice;
        if self.edge.step(volts(cv[1])).1 {
            v.reset();
        }
        v.cur_pitch_semi = 60.0 + 12.0 * volts(cv[0]).clamp(-6.0, 6.0);
        let mut bus = [0.0; 16];
        for (src, input) in sources.into_iter().zip(&cv[2..]) {
            if src != 0 && src < 16 {
                let slot = &mut bus[src as usize];
                *slot = (*slot + volts(*input) * 0.1).clamp(-1.0, 1.0);
            }
        }
        let mix = v.oscillator_mix(patch, &VoiceAuxMod::neutral(), &bus, 1.0 / sr);
        let [a, b, c] = v.doc_zoh.map(|x| x as f32 / 128.0);
        [mix, a, b, c]
    }

    pub fn filter(&mut self, input: [f32; 2], cutoff: f32, res: f32, cv: [Option<f32>; 2], sr: f32) -> [f32; 2] {
        let hz = cutoff * fast_exp2(volts(cv[0]).clamp(-10.0, 10.0));
        let q = (res + volts(cv[1]) * 0.1).clamp(0.0, 1.0);
        [self.voice.vcf.step(input[0], hz, q, sr), self.right.step(input[1], hz, q, sr)]
    }

    pub fn envelope(&mut self, env: &EnvRegs, reset: bool, cv: [Option<f32>; 3], sr: f32) -> f32 {
        let (high, rising) = self.edge.step(volts(cv[0]));
        let v = &mut self.voice;
        if rising {
            v.vel = (volts(cv[1].or(Some(10.0))) * 0.1).clamp(0.0, 1.0);
            v.envs[0].trigger(env, v.vel, reset);
        }
        v.envs[0].step(env, high, false, v.vel, volts(cv[2]) / 3.0, 1.0, 1.0 / sr) * 10.0
    }

    pub fn lfo(&mut self, regs: &LfoRegs, cv: [Option<f32>; 3], sr: f32) -> f32 {
        let v = &mut self.voice;
        if self.edge.step(volts(cv[0])).1 {
            v.lfos[0].trigger(regs);
        }
        let mut bus = [0.0; 16];
        bus[1] = volts(cv[2]) * 0.1;
        let speed = fast_exp2(volts(cv[1]).clamp(-6.0, 6.0));
        let wired = LfoRegs { cfg: (regs.cfg & 0xf0) | 1, ..*regs };
        v.lfos[0].step(&wired, &bus, &mut v.rng, speed / sr) * 5.0
    }
}

pub(crate) fn dca(input: [f32; 2], level: f32, pan: f32, env: Option<f32>, pan_cv: Option<f32>) -> [f32; 2] {
    let gain = level * (volts(env.or(Some(10.0))) * 0.1).clamp(0.0, 1.0);
    let gains = pan_gains((pan + volts(pan_cv) * 0.2).clamp(-1.0, 1.0));
    [0, 1].map(|ch| input[ch] * gain * gains[ch])
}

#[cfg(test)]
mod extra_tests {
    use super::*;

    #[test]
    fn dca_zero_gain_when_env_below_zero() {
        let out = dca([1.0, 1.0], 1.0, 0.0, Some(-5.0), None);
        assert_eq!(out, [0.0, 0.0]);
    }

    #[test]
    fn dca_defaults_env_to_ten_volts_and_stays_bounded() {
        let out = dca([1.0, -1.0], 1.0, 0.0, None, None);
        assert!(out.iter().all(|x| x.is_finite()));
        assert!(out[0].abs() <= 1.0 && out[1].abs() <= 1.0);
    }

    #[test]
    fn dca_full_scale_env_keeps_output_bounded() {
        let out = dca([1.0, 1.0], 1.0, 0.0, Some(10.0), None);
        assert!(out.iter().all(|x| x.is_finite()));
        assert!(out[0].abs() <= 1.0 && out[1].abs() <= 1.0);
    }

    #[test]
    fn dca_overdriven_env_clamps_gain_to_unit() {
        let out = dca([1.0, 1.0], 1.0, 0.0, Some(100.0), None);
        assert!(out.iter().all(|x| x.is_finite()));
        assert!(out[0].abs() <= 1.0 && out[1].abs() <= 1.0);
    }

    #[test]
    fn dca_nan_env_and_pan_cv_produce_finite_output() {
        let out = dca([1.0, 1.0], 1.0, 0.0, Some(f32::NAN), Some(f32::NAN));
        assert!(out.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn dca_pan_is_clamped_and_finite() {
        let out = dca([1.0, 1.0], 1.0, 5.0, Some(10.0), Some(5.0));
        assert!(out.iter().all(|x| x.is_finite()));
        assert!(out[0].abs() <= 1.0 && out[1].abs() <= 1.0);
    }

    #[test]
    fn dca_is_deterministic_for_same_inputs() {
        let a = dca([0.5, -0.5], 0.8, 0.3, Some(7.0), Some(2.0));
        let b = dca([0.5, -0.5], 0.8, 0.3, Some(7.0), Some(2.0));
        assert_eq!(a, b);
    }

    #[test]
    fn volts_falls_back_for_none_and_non_finite() {
        assert_eq!(volts(None), 0.0);
        assert_eq!(volts(Some(f32::NAN)), 0.0);
        assert_eq!(volts(Some(f32::INFINITY)), 0.0);
        assert_eq!(volts(Some(f32::NEG_INFINITY)), 0.0);
    }

    #[test]
    fn bank_returns_finite_values_for_default_patch() {
        let mut c = Components::default();
        let patch = Esq1Patch::default();
        let out = c.bank(&patch, [0, 0], [None, None, None, None], 48000.0);
        assert_eq!(out.len(), 4);
        assert!(out.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn bank_is_deterministic_for_same_inputs() {
        let patch = Esq1Patch::default();
        let mut a = Components::default();
        let mut b = Components::default();
        let out_a = a.bank(&patch, [0, 0], [None, None, None, None], 48000.0);
        let out_b = b.bank(&patch, [0, 0], [None, None, None, None], 48000.0);
        assert_eq!(out_a, out_b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_filter_matches_two_independent_filters_and_dca_preserves_sides() {
        let mut node = Components::default();
        let mut reference = Cem3379Filter::default();
        for i in 0..256 {
            let x = if i == 0 { 1.0 } else { 0.0 };
            let pair = node.filter([0.0, x], 1200.0, 0.25, [Some(1.0), Some(2.5)], 48000.0);
            assert_eq!(pair, [0.0, reference.step(x, 2400.0, 0.5, 48000.0)]);
            assert_eq!(dca(pair, 1.0, 0.0, None, Some(5.0)), pair);
            assert_eq!(dca(pair, 1.0, 0.0, Some(-5.0), None), [0.0; 2]);
        }
    }

    #[test]
    fn lfo_depth_and_trigger_replay() {
        let mut node = Components::default();
        let regs = LfoRegs::new(40, 0, 0, 0, LfoWave::Sawtooth, true, false, ModSrc::Off);
        assert_eq!(node.lfo(&regs, [None; 3], 48000.0), 0.0);
        let trigger = [Some(10.0), None, Some(10.0)];
        let first = node.lfo(&regs, trigger, 48000.0);
        assert!(first > 4.9);
        assert!(node.lfo(&regs, trigger, 48000.0) < first);
        node.lfo(&regs, [None; 3], 48000.0);
        assert_eq!(node.lfo(&regs, trigger, 48000.0), first);
    }
}
