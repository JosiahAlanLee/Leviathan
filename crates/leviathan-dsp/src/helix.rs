//! Two 256-plate strands evaluated analytically at the pickup, once per tick.
use crate::{bytebus_lab::SchmittGate, droid_math::exp, seance::sin_cos_turns, v_oct_to_hz};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub turns: f32,
    pub rotation: f32,
    pub reach: f32,
    pub coupling: f32,
    pub stride: u8,
    pub rate: u8,
    pub root: u8,
    pub gain: f32,
}
impl Default for Params {
    fn default() -> Self {
        Self {
            turns: 4.5,
            rotation: 0.,
            reach: 0.57,
            coupling: 0.8,
            stride: 11,
            rate: 4,
            root: 38,
            gain: 0.65,
        }
    }
}
impl Params {
    pub fn is_valid(self) -> bool {
        (1.0..=12.).contains(&self.turns)
            && [self.rotation, self.reach, self.coupling, self.gain]
                .iter()
                .all(|v| (0.0..=1.).contains(v))
            && (1..=32).contains(&self.stride)
            && (1..=16).contains(&self.rate)
            && (24..=72).contains(&self.root)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Mode {
    x: f32,
    y: f32,
    s: f32,
    c: f32,
}
impl Mode {
    pub(crate) fn excite(&mut self, hz: f32, amp: f32, decay: f32, sr: f32) {
        if hz >= sr * 0.46 {
            *self = Self::default();
            return;
        }
        let (s, c) = sin_cos_turns(hz / sr);
        let r = exp(-decay / sr);
        self.s = s * r;
        self.c = c * r;
        // Preserve instantaneous displacement across re-tuning.
        self.x = amp;
    }
    pub(crate) fn sample(&mut self) -> f32 {
        (self.x, self.y) = (
            self.c * self.x - self.s * self.y,
            self.s * self.x + self.c * self.y,
        );
        self.y
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Strand {
    pub pitch: f32,
    pub size: f32,
    pub gate: bool,
    pulse: u32,
    hit: [f32; 4],
    modes: [Mode; 3],
}
impl Strand {
    fn scan(&mut self, j: u8, b: usize, geom: [f32; 4], root: u8, transpose: f32, sr: f32) {
        let [turns, rotation, reach, coupling] = geom;
        let [last, amp, age, _] = self.hit;
        let d = (last - j as f32).abs();
        let d = d.min(256. - d);
        // Keep in sync with vs_helix in mesh/scene.wgsl.
        let wave =
            amp * coupling * 0.10 * exp(-d / 22. - age * 3.) * sin_cos_turns(d / 48. - age * 3.).0;
        let t = j as f32 / 256.;
        let phase = t * turns + rotation + 0.5 * b as f32 + wave;
        let (s, c) = sin_cos_turns(phase);
        if c < 1. - 2. * reach {
            return;
        }
        let width = 0.5 + 0.5 * sin_cos_turns(3. * phase + 5. * t).0;
        let length = 0.5 + 0.5 * sin_cos_turns(2. * phase - 7. * t).1;
        let degree = ((s + 1.) * 7. + 0.5) as usize;
        let midi = root as usize + 12 * (degree / 7) + [0, 2, 3, 5, 7, 9, 10][degree % 7] + 7 * b;
        self.pitch = ((midi as f32 - 60.) / 12. + transpose).clamp(-5., 5.);
        self.size = width * 10.;
        let velocity = 0.55 + 0.45 * width;
        self.hit = [j as f32, velocity, 0., phase];
        self.pulse = (sr * 0.025) as u32;
        let hz = v_oct_to_hz(self.pitch);
        let decay = 10. - 6. * length;
        for (mode, (ratio, level)) in self.modes.iter_mut().zip([
            (1., 0.32),
            (2.01, 0.14 * width),
            (3.98, 0.10 * width * width),
        ]) {
            mode.excite(hz * ratio, velocity * level, decay * ratio, sr);
        }
    }
    fn sample(&mut self, sr: f32) -> f32 {
        if self.hit[1] > 0. {
            self.hit[2] = (self.hit[2] + 1. / sr).min(10.);
        }
        self.gate = self.pulse > 0;
        self.pulse = self.pulse.saturating_sub(1);
        self.modes
            .iter_mut()
            .map(Mode::sample)
            .sum::<f32>()
            .clamp(-0.8, 0.8)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Engine {
    clock: SchmittGate,
    reset: SchmittGate,
    phase: f64,
    started: bool,
    geom: [f32; 4],
    pub strands: [Strand; 2],
    pub cursor: u8,
    pub tick: bool,
}
impl Engine {
    pub(crate) fn restart(&mut self, seed: u8) {
        *self = Self { cursor: seed, ..Self::default() };
    }

    pub fn frame(&self) -> [[f32; 4]; 4] {
        [
            self.geom,
            self.strands[0].hit,
            self.strands[1].hit,
            [
                self.cursor as f32,
                self.strands[0].gate as u8 as f32,
                self.strands[1].gate as u8 as f32,
                self.started as u8 as f32,
            ],
        ]
    }
    pub fn observe(&mut self, clock: Option<f32>, reset: Option<f32>) {
        self.clock.step(clock.unwrap_or(0.));
        self.reset.step(reset.unwrap_or(0.));
    }
    pub fn step(&mut self, p: Params, bpm: f64, sr: f32, inputs: [Option<f32>; 6]) -> [f32; 2] {
        let external = inputs[0].is_some();
        let [clk, rst, w, r, a, v] =
            inputs.map(|x| x.filter(|x| x.is_finite()).unwrap_or(0.).clamp(-10., 10.));
        let edge = self.clock.step(clk).1;
        if self.reset.step(rst).1 {
            self.started = false;
            self.phase = 0.;
            self.cursor = 0;
            self.strands = Default::default();
        }
        self.geom = [
            (p.turns + w).clamp(1., 12.),
            p.rotation + r * 0.1,
            (p.reach + a * 0.1).clamp(0., 1.),
            p.coupling,
        ];
        self.tick = if external {
            self.phase = 0.;
            edge
        } else {
            let tick = !self.started || self.phase >= 1.;
            if self.phase >= 1. {
                self.phase -= 1.;
            }
            self.phase += bpm.clamp(1., 999.) * p.rate as f64 / (60. * sr as f64);
            tick
        };
        if self.tick {
            if self.started {
                self.cursor = self.cursor.wrapping_add(p.stride);
            }
            self.started = true;
        }
        let mut mix = [0.; 2];
        for (b, s) in self.strands.iter_mut().enumerate() {
            let high = s.gate;
            if self.tick {
                s.pulse = 0;
                s.scan(self.cursor, b, self.geom, p.root, v, sr);
            }
            mix[b] = s.sample(sr);
            if self.tick && high {
                s.gate = false;
            }
        }
        let [l, r] = mix;
        [(l + 0.45 * r) * p.gain, (r + 0.45 * l) * p.gain]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preset_compiles_and_gain_only_mutes_the_monitor() {
        let graph = crate::patchbay::PatchGraph::preset_double_helix();
        assert!(!graph.is_empty() && graph.compile_error.is_none());
        let mut engine = Engine::default();
        let p = Params {
            gain: 0.,
            ..Default::default()
        };
        let mut cv = [None; 6];
        cv[2] = Some(2.);
        cv[5] = Some(1.);
        assert_eq!(engine.step(p, 120., 48000., cv), [0.; 2]);
        assert_eq!(engine.frame()[0][0], 6.5);
        assert!(engine.strands[0].gate);
        assert!((engine.strands[0].pitch - 2. / 12.).abs() < 1e-5);
    }

    #[test]
    fn held_clock_reset_and_opposite_pickups() {
        let mut e = Engine::default();
        let mut step = |clk, rst, rot| {
            e.step(
                Params::default(),
                120.,
                48000.,
                [Some(clk), Some(rst), None, Some(rot), None, None],
            );
            (e.cursor, e.tick, e.strands[0].gate, e.strands[1].gate)
        };
        assert_eq!(step(5., 0., 0.), (0, true, true, false));
        assert_eq!(step(5., 0., 0.), (0, false, true, false));
        step(0., 0., 0.);
        assert_eq!(step(5., 0., 0.).0, 11);
        assert_eq!(step(5., 5., 5.), (0, false, false, false));
        step(0., 0., 5.);
        assert_eq!(step(5., 0., 5.), (0, true, false, true));
    }
    #[test]
    fn displacement_changes_the_score() {
        let mut a = Engine::default();
        let mut b = a.clone();
        let mut different = false;
        for _ in 0..48000 {
            let p = Params::default();
            let audio = a.step(p, 120., 48000., [None; 6]);
            b.step(Params { coupling: 0., ..p }, 120., 48000., [None; 6]);
            assert!(audio.iter().all(|v| v.abs() <= 1.));
            different |= a.strands[0].pitch != b.strands[0].pitch;
        }
        assert!(different);
        assert_eq!(a.cursor, 77);
    }
}
