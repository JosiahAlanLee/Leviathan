//! A cylindrical spring lattice, a crossing detector and a clocked pickup.
//! No display state enters the simulation. One bounded field lives in PatchState.
use crate::{bytebus_lab::SchmittGate, helix::Mode, v_oct_to_hz};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub drive: f32,
    pub coupling: f32,
    pub damping: f32,
    pub threshold: f32,
    pub rate: u8,
    pub root: u8,
    pub gain: f32,
}
impl Default for Params {
    fn default() -> Self {
        Self {
            drive: 0.67,
            coupling: 0.64,
            damping: 0.32,
            threshold: 0.16,
            rate: 4,
            root: 38,
            gain: 0.72,
        }
    }
}
impl Params {
    pub fn is_valid(self) -> bool {
        [
            self.drive,
            self.coupling,
            self.damping,
            self.threshold,
            self.gain,
        ]
        .iter()
        .all(|v| (0.0..=1.).contains(v))
            && (1..=12).contains(&self.rate)
            && (24..=72).contains(&self.root)
    }
}

#[derive(Default, Clone, Copy)]
struct Crossing {
    id: u8,
    speed: f32,
}

/// Eight open-ended rows with periodic columns. Read all angles before
/// integrating positions so information travels one spring per substep.
struct Lattice {
    angle: [f32; 256],
    velocity: [f32; 256],
}
impl Default for Lattice {
    fn default() -> Self {
        Self {
            angle: [0.; 256],
            velocity: [0.; 256],
        }
    }
}
impl Lattice {
    fn kick(&mut self, id: u8, strength: f32) {
        let v = &mut self.velocity[id as usize];
        *v = (*v + strength).clamp(-18., 18.);
    }
    fn advance(&mut self, coupling: f32, damping: f32) -> Crossing {
        const DT: f32 = 1. / 120.;
        let mut peak = Crossing::default();
        for i in 0..256 {
            let x = self.angle[i];
            let ring = i / 32;
            let left = (i & !31) | ((i + 31) & 31);
            let right = (i & !31) | ((i + 1) & 31);
            let up = if ring == 7 { i } else { i + 32 };
            let down = if ring == 0 { i } else { i - 32 };
            let lap =
                self.angle[left] + self.angle[right] + self.angle[up] + self.angle[down] - 4. * x;
            let stiffness = 22. + ring as f32 * 9. + ((i * 13) % 17) as f32;
            let v = &mut self.velocity[i];
            *v = (*v + DT * (coupling * 220. * lap - stiffness * x - (0.45 + 5. * damping) * *v))
                .clamp(-18., 18.);
        }
        for (i, (x, v)) in self
            .angle
            .iter_mut()
            .zip(self.velocity.iter_mut())
            .enumerate()
        {
            let old = *x;
            *x += DT * *v;
            if x.abs() > 1. {
                *x = x.clamp(-1., 1.);
                *v *= -0.62;
            }
            if ((old < 0. && *x >= 0.) || (old > 0. && *x <= 0.)) && v.abs() > peak.speed {
                peak = Crossing {
                    id: i as u8,
                    speed: v.abs(),
                };
            }
        }
        peak
    }
}

#[derive(Default)]
struct Bell {
    modes: [Mode; 3],
    pan: f32,
    id: u8,
    light: f32,
}
impl Bell {
    fn ring(&mut self, c: Crossing, pitch: f32, level: f32, sr: f32) {
        self.id = c.id;
        self.light = level;
        self.pan = (c.id % 32) as f32 / 31.;
        let hz = v_oct_to_hz(pitch);
        let height = (c.id / 32) as f32 / 7.;
        for (m, (ratio, gain, decay)) in self.modes.iter_mut().zip([
            (1., 0.31, 3.5),
            (2.01 + height * 0.06, 0.14, 6.),
            (3.63 + height * 0.4, 0.13 * level, 11.),
        ]) {
            m.excite(hz * ratio, gain * level, decay, sr);
        }
    }
}

#[derive(Default)]
pub(crate) struct Engine {
    field: Lattice,
    clock: SchmittGate,
    reset: SchmittGate,
    started: bool,
    tick_phase: f64,
    physics_phase: f64,
    candidate: Crossing,
    driver: u8,
    voices: [Bell; 4],
    next: usize,
    pulse: u32,
    lockout: u32,
    pub gate: bool,
    pub event: bool,
    pub pitch: f32,
    pub velocity: f32,
    pub id: u8,
}
impl Engine {
    pub(crate) fn restart(&mut self, seed: u8) {
        *self = Self { driver: seed, ..Self::default() };
    }

    pub fn observe(&mut self, clk: Option<f32>, reset: Option<f32>) {
        self.clock.step(clk.unwrap_or_default());
        self.reset.step(reset.unwrap_or_default());
    }

    /// 256 signed angles packed four per word, then four (id, light) pairs.
    pub fn frame(&self) -> [[u32; 4]; 17] {
        let mut frame = [[0; 4]; 17];
        for (i, x) in self.field.angle.iter().enumerate() {
            let byte = (128. + 127. * x) as u32;
            frame[i / 16][i / 4 % 4] |= byte << (8 * (i % 4));
        }
        for (word, b) in frame[16].iter_mut().zip(&self.voices) {
            *word = b.id as u32 | (((255. * b.light) as u32) << 8);
        }
        frame
    }

    fn strike(&mut self, c: Crossing, root: u8, transpose: f32, sr: f32) {
        let row = c.id / 32;
        let degree = (row as usize * 2 + (c.id % 32) as usize / 6) % 16;
        let midi = root as usize + 12 * (degree / 5) + [0, 3, 5, 7, 10][degree % 5];
        self.pitch = ((midi as f32 - 60.) / 12. + transpose).clamp(-5., 5.);
        self.id = c.id;
        let level = (0.30 + c.speed * 0.10).min(1.);
        self.velocity = 10. * level;
        self.event = true;
        self.pulse = (sr * 0.022) as u32;
        self.lockout = (sr * 0.04) as u32;
        self.voices[self.next].ring(c, self.pitch, level, sr);
        self.next = (self.next + 1) % 4;
    }

    pub fn step(&mut self, p: Params, bpm: f64, sr: f32, inputs: [Option<f32>; 6]) -> [f32; 2] {
        let external = inputs[0].is_some();
        let [clk, rst, drive, couple, damp, transpose] = inputs.map(|x| {
            x.filter(|v| v.is_finite())
                .unwrap_or_default()
                .clamp(-10., 10.)
        });
        let edge = self.clock.step(clk).1;
        if self.reset.step(rst).1 {
            *self = Self {
                clock: self.clock,
                reset: self.reset,
                ..Default::default()
            };
        }
        self.event = false;
        let tick = if external {
            self.tick_phase = 0.;
            edge
        } else {
            let due = !self.started || self.tick_phase >= 1.;
            if self.tick_phase >= 1. {
                self.tick_phase -= 1.;
            }
            self.tick_phase += bpm.clamp(1., 999.) * p.rate as f64 / (60. * sr as f64);
            due
        };
        let coupling = (p.coupling + couple * 0.1).clamp(0., 1.);
        if tick {
            let force = (p.drive + drive * 0.1).clamp(0., 1.);
            // The first kick starts the piece. Later notes require a measured crossing.
            if !self.started {
                self.candidate = Crossing {
                    id: self.driver,
                    speed: force * 10.,
                };
            }
            self.started = true;
            let c = core::mem::take(&mut self.candidate);
            if c.speed > p.threshold * 10. && self.lockout == 0 {
                self.strike(c, p.root, transpose, sr);
                // Feed a little of the strike back into the next ring.
                self.field
                    .kick(c.id.wrapping_add(32), -0.38 * coupling * c.speed);
            }
            // Coprime stride visits every blade, alternating the direction of the impulse.
            self.field.kick(
                self.driver,
                if self.driver % 2 == 0 {
                    force * 15.
                } else {
                    -force * 15.
                },
            );
            self.driver = self.driver.wrapping_add(67);
        }
        self.physics_phase += 120. / sr as f64;
        if self.physics_phase >= 1. {
            self.physics_phase -= 1.;
            let peak = self
                .field
                .advance(coupling, (p.damping + damp * 0.1).clamp(0., 1.));
            if peak.speed > self.candidate.speed {
                self.candidate = peak;
            }
            for b in &mut self.voices {
                b.light *= 0.945;
            }
        }
        self.gate = self.pulse > 0;
        self.pulse = self.pulse.saturating_sub(1);
        self.lockout = self.lockout.saturating_sub(1);
        let mut mix = [0.; 2];
        for b in &mut self.voices {
            let x = b.modes.iter_mut().map(Mode::sample).sum::<f32>();
            mix[0] += x * (1. - 0.65 * b.pan);
            mix[1] += x * (0.35 + 0.65 * b.pan);
        }
        mix.map(|x| (p.gain * x).clamp(-1., 1.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_second_field_exceeds_the_fixed_patch_budget() {
        use crate::patchbay::{GraphError, PatchGraph};
        let mut graph = PatchGraph::preset_kinetic();
        assert!(graph.compile());
        graph.nodes[1] = graph.nodes[0];
        graph.nodes[1].id = 2;
        graph.node_count = 2;
        assert!(!graph.compile());
        assert_eq!(graph.compile_error, Some(GraphError::ProcessorCapacity));
    }

    #[test]
    fn coupling_carries_a_kick_across_the_seam() {
        let mut field = Lattice::default();
        field.kick(0, 8.);
        field.advance(1., 0.);
        field.advance(1., 0.);
        assert!(field.angle[31] > 0. && field.angle[32] > 0.);
        assert_eq!(field.angle[255], 0.);
    }
    #[test]
    fn clock_bursts_are_bounded_and_reset_replays() {
        let mut e = Engine::default();
        let mut last = None;
        let mut hits = 0;
        let mut first = [0.; 2];
        for i in 0..16000 {
            let clock = if i % 2 == 0 { 5. } else { 0. };
            let a = e.step(
                Params::default(),
                120.,
                8000.,
                [Some(clock), None, None, None, None, None],
            );
            if i == 0 {
                first = a;
            }
            assert!(a.iter().all(|v| v.abs() <= 1.));
            if e.event {
                if let Some(k) = last {
                    assert!(i - k >= 320);
                }
                last = Some(i);
                hits += 1;
            }
        }
        assert!(hits > 1);
        assert_eq!(
            first,
            e.step(
                Params::default(),
                120.,
                8000.,
                [Some(5.), Some(5.), None, None, None, None]
            )
        );
        assert_eq!(e.id, 0);
    }
    #[test]
    fn drive_and_coupling_change_the_score_even_when_muted() {
        let score = |drive, coupling| {
            let mut e = Engine::default();
            let mut ids = [None; 16];
            for i in 0..16000 {
                let mut cv = [None; 6];
                cv[2] = Some(drive);
                cv[3] = Some(coupling);
                assert_eq!(
                    e.step(
                        Params {
                            gain: 0.,
                            ..Default::default()
                        },
                        120.,
                        8000.,
                        cv
                    ),
                    [0.; 2]
                );
                if e.event {
                    ids[i / 1000] = Some(e.id);
                }
            }
            ids
        };
        assert_eq!(score(-10., 0.), [None; 16]);
        assert_ne!(score(0., 0.), score(0., -10.));
    }
}
