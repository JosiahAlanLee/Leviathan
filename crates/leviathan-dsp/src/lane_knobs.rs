//! Lane knobs for the newer engines: native OPM/OPZ `FM4` and the extended
//! sampler voice. Each knob bends the engine around the patch as it stands,
//! so a knob at its catalog default leaves the sound exactly as it was.

use leviathan_core::SoundLock;

use crate::lock_param;
use crate::spec::{machine_spec, LanePatch};
use crate::MachineKind;

/// The knob values `machine` owns on a step: the lane's when the lane is that
/// machine; otherwise only what the step locks, the rest at their defaults, so
/// a step that switches machine does not carry the lane machine's knobs over.
pub fn own_knobs(patch: &LanePatch, step: &SoundLock, machine: MachineKind) -> SoundLock {
    if patch.machine == machine {
        patch.resolve_lock(step)
    } else {
        step.resolved_with_base(machine as i16, &machine_spec(machine).default_params())
    }
}

/// Piecewise-linear bend through `(0, at0)`, `(default, base)` and `(1, at1)`.
#[inline]
pub(crate) fn bend(v: f32, default: f32, base: f32, at0: f32, at1: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v < default {
        at0 + (base - at0) * (v / default)
    } else if v > default {
        base + (at1 - base) * ((v - default) / (1.0 - default))
    } else {
        base
    }
}

#[inline]
fn bend_u8(v: f32, default: f32, base: u8, at0: u8, at1: u8) -> u8 {
    (bend(v, default, f32::from(base), f32::from(at0), f32::from(at1)) + 0.5) as u8
}

/// Carrier operators per OPM/OPZ algorithm, bit `i` = operator `i` in
/// connection order `[M1, C1, M2, C2]`.
const CARRIERS: [u8; 8] = [0b1000, 0b1000, 0b1000, 0b1000, 0b1010, 0b1110, 0b1110, 0b1111];

/// Moves a DT1 register value (`0..=3` up, `5..=7` down) by `steps`.
fn shift_dt1(dt1: u8, steps: i8) -> u8 {
    if steps == 0 {
        return dt1;
    }
    let signed = if dt1 & 4 == 0 { (dt1 & 3) as i8 } else { -((dt1 & 3) as i8) };
    let moved = (signed + steps).clamp(-3, 3);
    if moved >= 0 { moved as u8 } else { 4 | (-moved) as u8 }
}

macro_rules! fm4_lane_knobs {
    ($name:ident, $patch:ty) => {
        /// Applies the `FM4` lane knobs to a native chip patch: Decay and
        /// ModDecay set carrier and modulator envelope rates, FmIndex the
        /// modulator levels, Alg the algorithm, C:M the modulator multipliers,
        /// Op4 Fbk the feedback and Detune a spread of DT1 across O1..O3.
        /// Cutoff is applied after the chip (see `native_fm_cutoff`).
        pub(crate) fn $name(mut p: $patch, lock: &SoundLock) -> $patch {
            let knob = |slot: usize, default: f32| lock_param(lock, slot, default);
            p.alg = bend_u8(knob(3, 0.28), 0.28, p.alg & 7, 0, 7);
            p.fb = bend_u8(knob(6, 0.20), 0.20, p.fb & 7, 0, 7);
            let carriers = CARRIERS[usize::from(p.alg)];
            let detune = bend(knob(7, 0.50), 0.50, 0.0, -3.0, 3.0);
            let detune = (detune + if detune < 0.0 { -0.5 } else { 0.5 }) as i8;
            for (i, op) in p.ops.iter_mut().enumerate() {
                let carrier = (carriers >> i) & 1 != 0;
                let (decay, default) = if carrier { (knob(0, 0.35), 0.35) } else { (knob(5, 0.28), 0.28) };
                op.d1r = bend_u8(decay, default, op.d1r, op.d1r.max(26), op.d1r.min(2));
                op.d2r = bend_u8(decay, default, op.d2r, op.d2r.max(20), 0);
                op.rr = bend_u8(decay, default, op.rr, op.rr.max(13), op.rr.min(3));
                if !carrier {
                    op.tl = bend_u8(knob(1, 0.35), 0.35, op.tl, 127, op.tl.min(10));
                    op.mul = bend_u8(knob(4, 0.45), 0.45, op.mul, 0, 15);
                }
                if i < 3 {
                    op.dt1 = shift_dt1(op.dt1, if i == 1 { -detune } else { detune });
                }
            }
            p
        }
    };
}

fm4_lane_knobs!(opm_fm4_knobs, crate::ym2151::OpmChannelPatch);
fm4_lane_knobs!(opz_fm4_knobs, crate::ym2414::OpzChannelPatch);

/// `FM4` Cutoff after a native chip: low-pass below its default, high-pass
/// above, straight through at it. Returns the TPT `g` and whether to high-pass.
pub(crate) fn native_fm_cutoff(knob: f32, rate: f32) -> Option<(f32, bool)> {
    let knob = knob.clamp(0.0, 1.0);
    if knob == 0.5 {
        return None;
    }
    let high = knob > 0.5;
    let depth = (knob - 0.5).abs() * 2.0;
    // Low-pass 20 kHz -> 60 Hz; high-pass 20 Hz -> 1.2 kHz.
    let hz = if high { 20.0 * crate::droid_math::exp2(depth * 5.9) } else { 20_000.0 * crate::droid_math::exp2(-depth * 8.38) };
    let turns = (hz / rate).min(0.49) * 0.5;
    Some((crate::fast_sin_turns(turns) / crate::fast_sin_turns(turns + 0.25).max(1e-6), high))
}

/// Extended-sampler settings from the lane knobs, each neutral at its default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SamplerKnobs {
    /// Amplitude decay per output sample (`1.0` = none). Decay below 0.35.
    pub decay: f32,
    /// Converter hold rate in Hz, `None` = clean. ChipClk below 0.42.
    pub hold_hz: Option<f32>,
    /// Position wobble depth in seconds and rate in Hz. LpScan above 0.15.
    pub scan: Option<(f32, f32)>,
    /// Mode/Bit: one-shot below 0.33, as the region says to 0.66, then
    /// forward loop and (from 0.83) ping-pong while the gate is held.
    pub loop_mode: LoopMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoopMode {
    OneShot,
    Region,
    Forward,
    PingPong,
}

impl SamplerKnobs {
    pub(crate) fn from_lock(lock: &SoundLock, rate: f32) -> Self {
        let decay = lock_param(lock, 0, 0.35);
        let clock = lock_param(lock, 1, 0.42);
        let scan = lock_param(lock, 6, 0.15);
        let mode = lock_param(lock, 7, 0.55);
        Self {
            decay: if decay < 0.35 {
                // Time constant 20 ms at 0 up to about 5 s just below the default.
                let tau = 0.02 * crate::droid_math::exp2(8.0 * decay.max(0.0) / 0.35);
                1.0 - 1.0 / (tau * rate).max(1.0)
            } else {
                1.0
            },
            // 4 kHz at 0 up to 48 kHz just below the default.
            hold_hz: (clock < 0.42).then(|| 4_000.0 * crate::droid_math::exp2(3.585 * clock.max(0.0) / 0.42)),
            scan: (scan > 0.15).then(|| {
                let amount = (scan.min(1.0) - 0.15) / 0.85;
                (0.008 * amount, 0.3 + 5.7 * amount)
            }),
            loop_mode: if mode < 0.33 {
                LoopMode::OneShot
            } else if mode < 0.66 {
                LoopMode::Region
            } else if mode < 0.83 {
                LoopMode::Forward
            } else {
                LoopMode::PingPong
            },
        }
    }
}

/// Whether every extended-sampler knob sits where the voice ignores it, so an
/// export that lacks them still matches. `windowed` = Trim or Slices window.
pub fn extended_sampler_knobs_neutral(values: &[f32; 8], windowed: bool) -> bool {
    values[0] >= 0.35
        && values[1] >= 0.42
        && values[6] <= 0.15
        && (0.33..0.66).contains(&values[7])
        && (windowed || (values[4] <= 0.0 && values[5] >= 0.85))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fm4_knobs_leave_the_chip_patch_alone_at_their_defaults() {
        let patch = crate::ym2151::OpmChannelPatch::default();
        let mut lock = SoundLock::default();
        assert_eq!(opm_fm4_knobs(patch, &lock), patch);
        lock.values = [0.35, 0.35, 0.5, 0.28, 0.45, 0.28, 0.2, 0.5];
        lock.mask = 0xff;
        assert_eq!(opm_fm4_knobs(patch, &lock), patch);
        lock.values[1] = 1.0;
        assert_ne!(opm_fm4_knobs(patch, &lock), patch);
    }

    #[test]
    fn bend_at_default_returns_base() {
        assert_eq!(bend(0.5, 0.5, 0.0, -3.0, 3.0), 0.0);
        assert_eq!(bend(0.28, 0.28, 4.0, 0.0, 7.0), 4.0);
    }

    #[test]
    fn bend_clamps_inputs_and_hits_endpoints() {
        assert_eq!(bend(-1.0, 0.5, 0.0, -3.0, 3.0), -3.0);
        assert_eq!(bend(2.0, 0.5, 0.0, -3.0, 3.0), 3.0);
        assert!(bend(0.25, 0.5, 0.0, -3.0, 3.0).is_finite());
    }

    #[test]
    fn bend_is_symmetric_around_default() {
        let d = 0.5_f32;
        for &v in &[0.0_f32, 0.1, 0.25, 0.4, 0.5, 0.6, 0.75, 0.9, 1.0] {
            assert!((bend(v, d, 0.0, -3.0, 3.0) + bend(1.0 - v, d, 0.0, -3.0, 3.0)).abs() < 1e-6);
        }
    }

    #[test]
    fn shift_dt1_zero_steps_is_identity() {
        for dt1 in 0..8_u8 {
            assert_eq!(shift_dt1(dt1, 0), dt1);
        }
    }

    #[test]
    fn shift_dt1_clamps_to_plus_minus_three() {
        assert_eq!(shift_dt1(0, 100), 3);
        assert_eq!(shift_dt1(3, 100), 3);
        assert_eq!(shift_dt1(7, -100), 4 | 3);
        assert_eq!(shift_dt1(5, 100), 3);
        assert_eq!(shift_dt1(6, 1), 4 | 1);
    }

    #[test]
    fn extended_sampler_neutral_windowed_accepts_full_range_knobs() {
        let values = [0.35, 0.42, 0.5, 0.5, 0.5, 0.5, 0.15, 0.5];
        assert!(extended_sampler_knobs_neutral(&values, true));
    }

    #[test]
    fn extended_sampler_neutral_non_windowed_requires_zero_in_and_max_out() {
        let mut values = [0.35, 0.42, 0.5, 0.5, 0.0, 0.85, 0.15, 0.5];
        assert!(extended_sampler_knobs_neutral(&values, false));
        values[4] = 0.01;
        assert!(!extended_sampler_knobs_neutral(&values, false));
        values = [0.35, 0.42, 0.5, 0.5, 0.0, 0.84, 0.15, 0.5];
        assert!(!extended_sampler_knobs_neutral(&values, false));
    }

    #[test]
    fn extended_sampler_neutral_respects_scan_and_mode_bounds() {
        let mut values = [0.35, 0.42, 0.5, 0.5, 0.0, 0.85, 0.16, 0.5];
        assert!(!extended_sampler_knobs_neutral(&values, true));
        values[6] = 0.15;
        values[7] = 0.32;
        assert!(!extended_sampler_knobs_neutral(&values, true));
        values[7] = 0.67;
        assert!(!extended_sampler_knobs_neutral(&values, true));
        values[7] = 0.33;
        assert!(extended_sampler_knobs_neutral(&values, true));
    }

    #[test]
    fn extended_sampler_neutral_requires_decay_and_clock_at_or_above_default() {
        let values = [0.34, 0.42, 0.5, 0.5, 0.0, 0.85, 0.15, 0.5];
        assert!(!extended_sampler_knobs_neutral(&values, false));
        let values = [0.35, 0.41, 0.5, 0.5, 0.0, 0.85, 0.15, 0.5];
        assert!(!extended_sampler_knobs_neutral(&values, false));
    }

    #[test]
    fn opm_fm4_knobs_deterministic_for_same_inputs() {
        let patch = crate::ym2151::OpmChannelPatch::default();
        let mut lock = SoundLock::default();
        lock.values = [0.35, 0.9, 0.5, 0.28, 0.45, 0.28, 0.2, 0.5];
        lock.mask = 0xff;
        assert_eq!(opm_fm4_knobs(patch, &lock), opm_fm4_knobs(patch, &lock));
    }

    #[test]
    fn opm_fm4_knobs_with_empty_mask_leaves_patch_unchanged() {
        let patch = crate::ym2151::OpmChannelPatch::default();
        let lock = SoundLock::default();
        assert_eq!(opm_fm4_knobs(patch, &lock), patch);
    }
}
