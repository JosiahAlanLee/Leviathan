// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! Local elementary functions for the author-requested Droid ports.
//!
//! Source arguments and DSP state keep their original f32 arithmetic. The
//! elementary functions use wider intermediates so approximation error does
//! not dominate the trained models or accumulate through their feedback.
//! These are mathematical polynomials, not a copied platform libm.

/// Sine for the bounded arguments used by the Droid sources and filters.
/// Range reduction and the degree-17 polynomial are evaluated in f64, with
/// one final rounding to f32. Invalid or wildly out-of-domain inputs fail
/// silent; all source callers form arguments with magnitude below 128.
#[inline]
pub(crate) fn sin_radians(value: f32) -> f32 {
    use core::f64::consts::{FRAC_PI_2, PI, TAU};
    if !value.is_finite() || value.abs() > 1_000_000.0 {
        return 0.0;
    }
    let x = f64::from(value);
    let mut x = x - (x / TAU) as i32 as f64 * TAU;
    if x > PI {
        x -= TAU;
    }
    if x < -PI {
        x += TAU;
    }
    if x > FRAC_PI_2 {
        x = PI - x;
    }
    if x < -FRAC_PI_2 {
        x = -PI - x;
    }
    let xx = x * x;
    let p = 1.0
        + xx * (-1.0 / 6.0
            + xx * (1.0 / 120.0
                + xx * (-1.0 / 5040.0
                    + xx * (1.0 / 362880.0
                        + xx * (-1.0 / 39916800.0
                            + xx * (1.0 / 6227020800.0
                                + xx * (-1.0 / 1307674368000.0
                                    + xx * (1.0 / 355687428096000.0))))))));
    (x * p) as f32
}

/// Exponential for a finite argument in the f32 exponential range.
/// Reducing by ln(2) leaves |r| <= ln(2)/2; twelve Taylor terms make the
/// polynomial error much smaller than f32 rounding. Its power-of-two factor
/// is a normal f64 even when the final f32 result is subnormal.
#[inline]
fn exp_wide(x: f64) -> f64 {
    use core::f64::consts::{LN_2, LOG2_E};
    let scaled = x * LOG2_E;
    let exponent = (scaled + if scaled >= 0.0 { 0.5 } else { -0.5 }) as i32;
    let remainder = x - f64::from(exponent) * LN_2;
    let mut term = 1.0;
    let mut sum = 1.0;
    for n in 1..=12 {
        term *= remainder / f64::from(n);
        sum += term;
    }
    let power = f64::from_bits(((exponent + 1023) as u64) << 52);
    sum * power
}

/// Accurate f32 exponential with finite saturation on invalid/overflowing
/// input. Droid uses this for bounded, finite time/filter coefficients.
#[inline]
pub(crate) fn exp(value: f32) -> f32 {
    if value.is_nan() {
        return 1.0;
    }
    if value >= 88.722_84 {
        return f32::MAX;
    }
    if value <= -104.0 {
        return 0.0;
    }
    (exp_wide(f64::from(value)) as f32).min(f32::MAX)
}

/// Accurate power of two for the Droid filter/pitch mappings, with finite
/// saturation outside the f32 range. No argument-dependent iteration.
#[inline]
pub(crate) fn exp2(value: f32) -> f32 {
    if value.is_nan() {
        return 1.0;
    }
    if value >= 128.0 {
        return f32::MAX;
    }
    if value <= -150.0 {
        return 0.0;
    }
    (exp_wide(f64::from(value) * core::f64::consts::LN_2) as f32).min(f32::MAX)
}

/// Wide power of two for the original double-precision granular pitch step
/// and imprint harmonic gains. The finite input range covers both sources.
#[inline]
pub(crate) fn exp2_wide(value: f64) -> f64 {
    if value.is_nan() {
        return 1.0;
    }
    if value >= 128.0 {
        return f64::from(f32::MAX);
    }
    if value <= -150.0 {
        return 0.0;
    }
    exp_wide(value * core::f64::consts::LN_2)
}

/// Hyperbolic tangent for both trained networks and the Droid shaper.
/// The small-input series avoids cancellation in exp(2*x)-1. Saturation at
/// |x| >= 10 is already indistinguishable from +/-1 in f32.
#[inline]
pub(crate) fn tanh(value: f32) -> f32 {
    if value.is_nan() {
        return 0.0;
    }
    let magnitude = value.abs();
    if magnitude >= 10.0 {
        return if value < 0.0 { -1.0 } else { 1.0 };
    }
    let x = f64::from(value);
    if magnitude < 0.0001 {
        let xx = x * x;
        return (x * (1.0 + xx * (-1.0 / 3.0 + xx * (2.0 / 15.0)))) as f32;
    }
    let e = exp_wide(2.0 * f64::from(magnitude));
    let y = ((e - 1.0) / (e + 1.0)) as f32;
    if value < 0.0 {
        -y
    } else {
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_math_matches_libm_across_droid_domains() {
        for n in -16_384..=16_384 {
            let x = n as f32 / 128.0;
            assert!((sin_radians(x) - x.sin()).abs() <= 1.2e-7, "sin({x})");
            let x = n as f32 / 2048.0;
            assert!((tanh(x) - x.tanh()).abs() <= 1.2e-7, "tanh({x})");
            let x = n as f32 / 2048.0;
            assert!((exp(x) - x.exp()).abs() <= x.exp() * 1.2e-7, "exp({x})");
            assert!((exp2(x) - x.exp2()).abs() <= x.exp2() * 1.2e-7, "exp2({x})");
        }
        for x in [-1.0e-20_f32, -1.0e-7, -0.0001, 0.0, 1.0e-7, 0.0001] {
            assert!((tanh(x) - x.tanh()).abs() <= x.abs() * 1.2e-7);
        }
    }

    #[test]
    fn malformed_math_inputs_have_finite_results() {
        for x in [
            f32::NAN,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::MAX,
            -f32::MAX,
        ] {
            assert!(sin_radians(x).is_finite());
            assert!(tanh(x).is_finite());
            assert!(exp(x).is_finite());
            assert!(exp2(x).is_finite());
        }
        assert_eq!(tanh(-0.0).to_bits(), (-0.0_f32).to_bits());
    }

    #[test]
    fn sin_radians_handles_range_reduction_boundaries() {
        use core::f32::consts::{FRAC_PI_2, PI, TAU};
        assert!(sin_radians(0.0).abs() <= 1.0e-7);
        assert!(sin_radians(TAU).abs() <= 1.0e-6);
        assert!(sin_radians(PI).abs() <= 1.0e-6);
        assert!((sin_radians(FRAC_PI_2) - 1.0).abs() <= 1.0e-6);
        assert!((sin_radians(-FRAC_PI_2) + 1.0).abs() <= 1.0e-6);
        assert!((sin_radians(3.0 * FRAC_PI_2) + 1.0).abs() <= 1.0e-6);
    }

    #[test]
    fn sin_radians_stays_bounded_across_droid_domain() {
        for n in -32_768..=32_768 {
            let x = n as f32 / 256.0;
            let y = sin_radians(x);
            assert!(y.is_finite());
            assert!(y.abs() <= 1.0 + 1.0e-6, "sin({x}) = {y}");
        }
    }

    #[test]
    fn sin_radians_out_of_domain_returns_zero() {
        assert_eq!(sin_radians(1_000_000.1), 0.0);
        assert_eq!(sin_radians(-1_000_000.1), 0.0);
        assert_eq!(sin_radians(f32::INFINITY), 0.0);
        assert_eq!(sin_radians(f32::NEG_INFINITY), 0.0);
        assert_eq!(sin_radians(f32::NAN), 0.0);
        assert_eq!(sin_radians(f32::MAX), 0.0);
        assert_eq!(sin_radians(-f32::MAX), 0.0);
        // Documented domain edge (|x| <= 1_000_000) still computes.
        assert!(sin_radians(1_000_000.0).is_finite());
    }

    #[test]
    fn exp_basics_and_saturation() {
        assert_eq!(exp(0.0), 1.0);
        assert_eq!(exp(-0.0), 1.0);
        assert_eq!(exp(88.722_84_f32), f32::MAX);
        assert_eq!(exp(f32::MAX), f32::MAX);
        assert_eq!(exp(f32::INFINITY), f32::MAX);
        assert_eq!(exp(100.0), f32::MAX);
        assert_eq!(exp(-104.0_f32), 0.0);
        assert_eq!(exp(-200.0), 0.0);
        assert_eq!(exp(f32::NEG_INFINITY), 0.0);
        assert_eq!(exp(f32::NAN), 1.0);
    }

    #[test]
    fn exp_is_finite_and_non_negative_in_range() {
        for n in -10_400..=8_872 {
            let x = n as f32 / 100.0;
            let y = exp(x);
            assert!(y.is_finite(), "exp({x}) = {y}");
            assert!(y >= 0.0, "exp({x}) = {y}");
        }
    }

    #[test]
    fn exp2_basics_and_saturation() {
        assert_eq!(exp2(0.0), 1.0);
        assert_eq!(exp2(1.0), 2.0);
        assert_eq!(exp2(10.0), 1024.0);
        assert_eq!(exp2(-1.0), 0.5);
        assert!((exp2(0.5) - 2.0_f32.sqrt()).abs() <= 1.0e-6);
        assert_eq!(exp2(128.0), f32::MAX);
        assert_eq!(exp2(f32::MAX), f32::MAX);
        assert_eq!(exp2(f32::INFINITY), f32::MAX);
        assert_eq!(exp2(-150.0), 0.0);
        assert_eq!(exp2(-200.0), 0.0);
        assert_eq!(exp2(f32::NEG_INFINITY), 0.0);
        assert_eq!(exp2(f32::NAN), 1.0);
    }

    #[test]
    fn exp2_is_finite_and_non_negative_in_range() {
        for n in -14_999..=127 {
            let x = n as f32 / 100.0;
            let y = exp2(x);
            assert!(y.is_finite(), "exp2({x}) = {y}");
            assert!(y >= 0.0, "exp2({x}) = {y}");
        }
    }

    #[test]
    fn exp_and_exp2_agree_where_both_defined() {
        use core::f32::consts::LOG2_E;
        for n in -5_000..=5_000 {
            let x = n as f32 / 100.0;
            let via_exp = exp(x);
            let via_exp2 = exp2(x * LOG2_E);
            let rel = (via_exp - via_exp2).abs() / via_exp.max(1.0e-30);
            assert!(rel <= 1.0e-5, "exp vs exp2 at {x}: {via_exp} vs {via_exp2}");
        }
    }

    #[test]
    fn tanh_basics_and_saturation() {
        assert_eq!(tanh(0.0), 0.0);
        assert_eq!(tanh(-0.0).to_bits(), (-0.0_f32).to_bits());
        assert_eq!(tanh(10.0), 1.0);
        assert_eq!(tanh(-10.0), -1.0);
        assert_eq!(tanh(f32::MAX), 1.0);
        assert_eq!(tanh(-f32::MAX), -1.0);
        assert_eq!(tanh(f32::INFINITY), 1.0);
        assert_eq!(tanh(f32::NEG_INFINITY), -1.0);
        assert_eq!(tanh(f32::NAN), 0.0);
        assert!((tanh(1.0) - 1.0_f32.tanh()).abs() <= 2.0e-7);
    }

    #[test]
    fn tanh_small_input_series_path() {
        // Magnitude < 0.0001 takes the series path; exercise both sides of the cutoff.
        for x in [-0.000099_f32, -0.00005, -0.0001, 0.0, 0.0001, 0.00005, 0.000099] {
            let y = tanh(x);
            assert!(y.is_finite(), "tanh({x}) = {y}");
            assert!((y - x).abs() <= 1.0e-10, "tanh({x}) = {y}");
        }
    }

    #[test]
    fn tanh_is_odd_and_bounded() {
        for n in -10_000..=10_000 {
            let x = n as f32 / 100.0;
            let y = tanh(x);
            assert!(y.is_finite(), "tanh({x}) = {y}");
            assert!(y.abs() <= 1.0, "tanh({x}) = {y}");
            assert_eq!(tanh(-x).to_bits(), (-y).to_bits(), "oddness at {x}");
        }
    }

    #[test]
    fn math_functions_are_deterministic() {
        let inputs = [
            0.0_f32,
            1.0,
            -1.0,
            3.141_592_7,
            -2.718_281_8,
            1.0e-6,
            -1.0e-6,
            0.5,
            -20.0,
            90.0,
            -120.0,
        ];
        for &x in &inputs {
            assert_eq!(sin_radians(x).to_bits(), sin_radians(x).to_bits());
            assert_eq!(exp(x).to_bits(), exp(x).to_bits());
            assert_eq!(exp2(x).to_bits(), exp2(x).to_bits());
            assert_eq!(tanh(x).to_bits(), tanh(x).to_bits());
        }
    }
}
