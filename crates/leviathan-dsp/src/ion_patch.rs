//! The Ion's filter, oscillator bank, drive, envelope and LFO as patch bay modules.
//!
//! Volts follow the patch bay: 1 V/oct with 0 V at middle C, gates high at 1 V,
//! unipolar CV 0..10 V and bipolar CV ±5 V.

use crate::bytebus_lab::SchmittGate;
use crate::ion::{
    eval_lfo_quadrature_8, IonAdssrParams, IonAdssrState, IonDriveState, IonDriveType, IonFilterState, IonFilterType,
    IonFmAlg, IonOscBankOut, IonOscModInputs, IonOscParams, IonSyncMode, IonVoice,
};

/// Comb delay per channel: 2048 samples reaches 23 Hz at 48 kHz, as the eight-part Ion does.
pub const COMB_LEN: usize = 2048;

/// A stereo Ion filter: one Ion filter per channel.
pub type StereoFilter = [IonFilterState<COMB_LEN>; 2];

pub const fn stereo_filter() -> StereoFilter {
    let one = IonFilterState { z: [0.0; 16], comb_write: 0, last_kind: 0, _pad: 0, comb_damp_z: 0.0, comb_buf: [0.0; COMB_LEN] };
    [one, one]
}

/// One sample of a stereo Ion filter. Cutoff CV is 1 V/oct; resonance CV adds 0.1 per volt.
#[allow(clippy::too_many_arguments)]
pub fn filter(
    state: &mut StereoFilter,
    input: [f32; 2],
    kind: IonFilterType,
    cutoff_hz: f32,
    resonance: f32,
    cutoff_cv: Option<f32>,
    resonance_cv: Option<f32>,
    rate: f32,
) -> [f32; 2] {
    let cutoff = (cutoff_hz * crate::droid_math::exp2(finite(cutoff_cv).clamp(-10.0, 10.0))).clamp(20.0, 20_000.0);
    let resonance = (resonance + finite(resonance_cv) * 0.1).clamp(0.0, 1.0);
    let inv = 1.0 / rate;
    [0, 1].map(|ch| state[ch].tick_filter(finite(Some(input[ch])), kind, cutoff, resonance, rate, inv))
}

fn finite(v: Option<f32>) -> f32 {
    v.filter(|v| v.is_finite()).unwrap_or(0.0)
}

/// State of the small Ion modules, kept on every patch node.
#[derive(Clone, Copy)]
pub struct IonNode {
    voice: IonVoice<4>,
    drive: IonDriveState,
    env: IonAdssrState,
    env_gate: SchmittGate,
    lfo_phase: f32,
    lfo_reset: SchmittGate,
}

impl Default for IonNode {
    fn default() -> Self {
        // SAFETY: every field is a number, a bool or an array of them, so all-zero
        // bytes are a valid value.
        let mut node: Self = unsafe { core::mem::zeroed() };
        node.reset();
        node
    }
}

impl IonNode {
    pub fn reset(&mut self) {
        // SAFETY: as in Default.
        *self = unsafe { core::mem::zeroed() };
        for (i, osc) in self.voice.oscs.iter_mut().enumerate() {
            osc.rng_state = 0x9E37_79B9 ^ (i as u32 + 1);
        }
    }

    /// The three-oscillator bank. V/Oct sets the pitch; FM CV adds 0.1 per volt to the
    /// FM amount; Shape CV adds 0.2 per volt to every oscillator's shape.
    #[allow(clippy::too_many_arguments)]
    pub fn oscillators(
        &mut self,
        oscs: &[IonOscParams; 3],
        sync: IonSyncMode,
        fm: IonFmAlg,
        fm_amt: f32,
        drift: f32,
        v_oct: Option<f32>,
        fm_cv: Option<f32>,
        shape_cv: Option<f32>,
        rate: f32,
    ) -> IonOscBankOut {
        self.voice.note_pitch_voct = finite(v_oct).clamp(-6.0, 6.0);
        let shape = finite(shape_cv) * 0.2;
        let mods = IonOscModInputs {
            pitch_wheel_oct: 0.0,
            osc_pitch_mod_oct: [0.0; 3],
            osc_shape_mod: [shape; 3],
            fm_amt: (fm_amt + finite(fm_cv) * 0.1).clamp(0.0, 1.0),
            analog_drift: drift,
        };
        self.voice.tick_oscillators(oscs, sync, fm, &mods, 1.0 / rate)
    }

    /// The drive stage. Drive CV adds 0.1 per volt to the drive level.
    pub fn drive(&mut self, input: [f32; 2], kind: IonDriveType, level: f32, output: f32, cv: Option<f32>, rate: f32) -> [f32; 2] {
        let level = (level + finite(cv) * 0.1).clamp(0.0, 1.0);
        let input = input.map(|x| if x.is_finite() { x } else { 0.0 });
        let (l, r) = self.drive.tick_drive(input[0], input[1], kind, level, output, 1.0 / rate);
        [l, r]
    }

    /// The envelope, 0..10 V. Velocity CV is 0..10 V; unpatched plays full velocity.
    pub fn envelope(&mut self, env: &IonAdssrParams, gate: Option<f32>, velocity: Option<f32>, rate: f32) -> f32 {
        let was_high = self.env_gate.level();
        let (high, rising) = self.env_gate.step(gate.unwrap_or(0.0));
        if rising {
            self.env.trigger_on(false, env.legato_reset);
        } else if was_high && !high {
            self.env.trigger_off(env.free_run);
        }
        let velocity = velocity.map_or(1.0, |v| finite(Some(v)) * 0.1).clamp(0.0, 1.0);
        self.env.tick_adssr(env, velocity, velocity, false, 1.0 / rate) * 10.0
    }

    /// The LFO's eight quadrature shapes at ±5 V: sine, cosine, triangle, cosine
    /// triangle, saw, cosine saw, square, cosine square. Rate CV is 1 V/oct; a
    /// rising edge on Reset restarts the cycle.
    pub fn lfo(&mut self, rate_hz: f32, rate_cv: Option<f32>, reset: Option<f32>, rate: f32) -> [f32; 8] {
        if self.lfo_reset.step(reset.unwrap_or(0.0)).1 {
            self.lfo_phase = 0.0;
        }
        let shapes = eval_lfo_quadrature_8(self.lfo_phase, 5.0);
        let hz = (rate_hz * crate::droid_math::exp2(finite(rate_cv).clamp(-10.0, 10.0))).clamp(0.0, rate * 0.25);
        self.lfo_phase += hz / rate;
        self.lfo_phase -= self.lfo_phase as u32 as f32;
        shapes
    }
}

/// Saved-parameter checks for the Ion modules.
pub fn valid_osc(osc: &IonOscParams) -> bool {
    (-3..=3).contains(&osc.octave)
        && (-12..=12).contains(&osc.semitone)
        && osc.fine_cents.is_finite()
        && (-100.0..=100.0).contains(&osc.fine_cents)
        && (-1.0..=1.0).contains(&osc.shape)
}

pub fn valid_env(env: &IonAdssrParams) -> bool {
    let time = |t: f32| (0.0..=60.0).contains(&t);
    let unit = |v: f32| (0.0..=1.0).contains(&v);
    time(env.attack_s)
        && time(env.decay_s)
        && (0.0..=100.0).contains(&env.sustain_time_s) // above 30 s holds, as on the Ion
        && time(env.release_s)
        && unit(env.sustain_lvl)
        && unit(env.velocity_amt)
        && unit(env.rel_vel_amt)
}
