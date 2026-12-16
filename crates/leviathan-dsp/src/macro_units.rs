//! Control mappings shared by the voices and desktop readouts.
//! Inputs are normalized. Times are envelope constants in seconds.

pub use crate::fs77::{vowel_formant_pair_hz, Fs77Algorithm};

pub fn fs77_algorithm(p: f32) -> (Fs77Algorithm, f32) {
    crate::fs77::Voice::decode_alg_and_ratio(p)
}

#[inline]
pub fn fs77_decay(p: f32, gate: bool) -> f32 {
    if gate {
        0.05 + 3.10 * p * p
    } else {
        0.012 + 0.85 * p * p
    }
}

#[inline]
pub fn legacy_decay(p: f32) -> f32 {
    0.04 + 0.85 * p.clamp(0.03, 0.98)
}

#[inline]
pub fn kick_sweep_hz(p: f32) -> f32 {
    175.0 + (p - 0.5) * 160.0
}

#[inline]
pub fn prism_pick(p: f32) -> f32 {
    0.065 + 0.87 * p
}

#[inline]
pub fn prism_register(p: f32) -> usize {
    crate::voice::choice(p, 3)
}

#[inline]
pub fn prism_life(p: f32) -> f32 {
    0.14 + 3.2 * p * p
}

#[inline]
pub fn droid_attack(p: f32) -> f32 {
    0.001 + 0.3 * p * p
}

#[inline]
pub fn droid_release(p: f32) -> f32 {
    0.005 + 2.0 * p * p
}
