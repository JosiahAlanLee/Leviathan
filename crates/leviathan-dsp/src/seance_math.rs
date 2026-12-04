// SPDX-License-Identifier: BSD-3-Clause
//! Stable `core` square-root dispatch without a libm dependency.
//!
//! Use exact hardware square roots where the compilation target guarantees the
//! instruction set. Other targets retain the original four-iteration estimate.

#[inline]
pub(super) fn sqrt_f32(x: f32) -> f32 {
    // Preserve Séance's signal-sanitizing contract, including +infinity and -0.
    if !(x > 0.0) || !x.is_finite() {
        return 0.0;
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "sse"))]
    {
        use core::arch::x86_64::{_mm_cvtss_f32, _mm_set_ss, _mm_sqrt_ss};
        // SAFETY: the cfg guard guarantees SSE in the target's minimum CPU
        // contract. Stable core intrinsics need no runtime feature detection.
        unsafe { _mm_cvtss_f32(_mm_sqrt_ss(_mm_set_ss(x))) }
    }
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        use core::arch::aarch64::{vdup_n_f32, vget_lane_f32, vsqrt_f32};
        // SAFETY: the cfg guard guarantees NEON and lane 0 exists in float32x2_t.
        // This includes the ordinary macOS and Android AArch64 targets.
        unsafe { vget_lane_f32::<0>(vsqrt_f32(vdup_n_f32(x))) }
    }
    #[cfg(not(any(
        all(target_arch = "x86_64", target_feature = "sse"),
        all(target_arch = "aarch64", target_feature = "neon"),
    )))]
    {
        portable_positive_sqrt(x)
    }
}

/// Preserve the established approximation for the other DSP modules that use
/// `seance::sqrt_f32`. Only the spectral scheduler opts into hardware dispatch.
#[inline]
pub(super) fn portable_sqrt_f32(x: f32) -> f32 {
    if !(x > 0.0) || !x.is_finite() {
        return 0.0;
    }
    portable_positive_sqrt(x)
}

#[inline]
fn portable_positive_sqrt(x: f32) -> f32 {
    let guess_bits = (x.to_bits() >> 1) + 0x1fc0_0000_u32;
    let mut y = f32::from_bits(guess_bits);
    y = 0.5_f32 * (y + x / y);
    y = 0.5_f32 * (y + x / y);
    y = 0.5_f32 * (y + x / y);
    y = 0.5_f32 * (y + x / y);
    y
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_root_preserves_invalid_input_sanitizing() {
        for x in [
            0.0,
            -0.0,
            -1.0,
            -f32::MIN_POSITIVE,
            -f32::MAX,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
            f32::from_bits(0x7fa0_0001),
            f32::from_bits(0xffc0_0001),
        ] {
            assert_eq!(sqrt_f32(x).to_bits(), 0, "input {x:?}");
            assert_eq!(portable_sqrt_f32(x).to_bits(), 0, "portable input {x:?}");
        }
    }

    #[test]
    fn square_root_covers_all_normal_exponents_and_extremes() {
        let mut seed = 0x6d2b_79f5u32;
        for exponent in 1..255 {
            for _ in 0..128 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let x = f32::from_bits((exponent << 23) | (seed & 0x007f_ffff));
                check_normal(x);
            }
        }
        for x in [f32::MIN_POSITIVE, 0.25, 1.0, 2.0, 4.0, 16.0, f32::MAX] {
            check_normal(x);
        }
    }

    fn check_normal(x: f32) {
        let reference = x.sqrt();
        let portable = portable_sqrt_f32(x);
        assert!(
            portable.to_bits().abs_diff(reference.to_bits()) <= 1,
            "fallback {x:e}"
        );
        let actual = sqrt_f32(x);
        assert!(actual.is_finite() && actual > 0.0);
        #[cfg(any(
            all(target_arch = "x86_64", target_feature = "sse"),
            all(target_arch = "aarch64", target_feature = "neon"),
        ))]
        assert_eq!(actual.to_bits(), reference.to_bits(), "hardware {x:e}");
        #[cfg(not(any(
            all(target_arch = "x86_64", target_feature = "sse"),
            all(target_arch = "aarch64", target_feature = "neon"),
        )))]
        assert_eq!(
            actual.to_bits(),
            portable.to_bits(),
            "fallback dispatch {x:e}"
        );
    }

    #[test]
    fn square_root_handles_positive_subnormal_inputs() {
        for bits in [1, 2, 0x0001_0000, 0x003f_ffff, 0x007f_ffff] {
            let x = f32::from_bits(bits);
            let actual = sqrt_f32(x);
            assert!(actual.is_finite() && actual > 0.0);
            #[cfg(any(
                all(target_arch = "x86_64", target_feature = "sse"),
                all(target_arch = "aarch64", target_feature = "neon"),
            ))]
            assert_eq!(
                actual.to_bits(),
                x.sqrt().to_bits(),
                "hardware subnormal {bits:#x}"
            );
            #[cfg(not(any(
                all(target_arch = "x86_64", target_feature = "sse"),
                all(target_arch = "aarch64", target_feature = "neon"),
            )))]
            assert_eq!(actual.to_bits(), portable_positive_sqrt(x).to_bits());
        }
    }

    #[test]
    fn sqrt_f32_is_deterministic_across_repeated_calls() {
        let mut seed = 0x2545_f491u32;
        for _ in 0..512 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let x = f32::from_bits((seed & 0x7f80_0000) | (seed >> 9));
            let first = sqrt_f32(x);
            let second = sqrt_f32(x);
            assert_eq!(first.to_bits(), second.to_bits(), "input {x:e}");
            let p_first = portable_sqrt_f32(x);
            let p_second = portable_sqrt_f32(x);
            assert_eq!(p_first.to_bits(), p_second.to_bits(), "portable {x:e}");
        }
    }

    #[test]
    fn sqrt_f32_never_returns_nan_or_infinity() {
        // Sweep exponents and mantissas, including the sign bit, to confirm
        // the sanitizing contract: every finite input yields a finite result,
        // and only positive finite inputs yield a positive result.
        for exponent in 0..256u32 {
            for mantissa_step in 0..16u32 {
                for sign in 0..2u32 {
                    let bits = (sign << 31) | (exponent << 23) | (mantissa_step << 19);
                    let x = f32::from_bits(bits);
                    let actual = sqrt_f32(x);
                    assert!(actual.is_finite(), "input {x:e} (bits {bits:#010x})");
                    assert!(actual >= 0.0, "input {x:e}");
                    if x > 0.0 && x.is_finite() {
                        assert!(actual > 0.0, "input {x:e}");
                    } else {
                        assert_eq!(actual.to_bits(), 0, "input {x:e}");
                    }
                    let portable = portable_sqrt_f32(x);
                    assert!(portable.is_finite() && portable >= 0.0, "portable {x:e}");
                }
            }
        }
    }

    #[test]
    fn sqrt_f32_is_monotone_nondecreasing_over_positive_inputs() {
        // Log-spaced positive inputs across the whole exponent range.
        let mut prev = f32::MIN_POSITIVE;
        let mut x = prev;
        let mut count = 0usize;
        while x < f32::MAX {
            let y = sqrt_f32(x);
            assert!(y > 0.0 && y.is_finite());
            let prev_y = sqrt_f32(prev);
            assert!(y >= prev_y, "monotonicity violated at {x:e} ({y:e} < {prev_y:e})");
            prev = x;
            x *= 1.5_f32;
            count += 1;
            if count > 10_000 {
                break;
            }
        }
        assert!(count > 100, "expected a meaningful sweep, got {count}");
    }

    #[test]
    fn sqrt_f32_squares_back_to_input_within_tolerance() {
        let mut seed = 0x1b4c_6d3au32;
        for _ in 0..256 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            // Positive normal input spanning the exponent range.
            let bits = (1u32 + (seed % 254)) << 23 | (seed >> 8 & 0x007f_ffff);
            let x = f32::from_bits(bits);
            let s = sqrt_f32(x);
            let rel_err = ((s * s) - x).abs() / x;
            assert!(rel_err < 1.0e-5, "x {x:e}, s {s:e}, rel_err {rel_err:e}");
        }
    }

    #[test]
    fn sqrt_f32_matches_hardware_reference_across_exponent_range() {
        // Hardware path (when present) must equal x.sqrt() bit-for-bit;
        // the portable path must stay within 1 ulp.
        for exponent in 1..255u32 {
            let bits = (exponent << 23) | 0x0040_0000;
            let x = f32::from_bits(bits);
            let reference = x.sqrt();
            let portable = portable_sqrt_f32(x);
            assert!(
                portable.to_bits().abs_diff(reference.to_bits()) <= 1,
                "portable {x:e}"
            );
            let actual = sqrt_f32(x);
            #[cfg(any(
                all(target_arch = "x86_64", target_feature = "sse"),
                all(target_arch = "aarch64", target_feature = "neon"),
            ))]
            assert_eq!(actual.to_bits(), reference.to_bits(), "hardware {x:e}");
            #[cfg(not(any(
                all(target_arch = "x86_64", target_feature = "sse"),
                all(target_arch = "aarch64", target_feature = "neon"),
            )))]
            assert_eq!(actual.to_bits(), portable.to_bits(), "fallback {x:e}");
        }
    }

    #[test]
    fn sqrt_f32_handles_extreme_exponents_and_zero_sign_variants() {
        // Minimum and maximum normal positives plus the subnormal edge.
        for x in [
            f32::MIN_POSITIVE,
            f32::MIN_POSITIVE * 2.0,
            f32::MAX,
            f32::from_bits(1), // smallest subnormal
            f32::from_bits(0x007f_ffff), // largest subnormal
        ] {
            let s = sqrt_f32(x);
            assert!(s.is_finite() && s > 0.0, "input {x:e}");
            assert!(s <= x.sqrt() * 1.000_001_f32 + 1.0e-30_f32);
        }
        // Zero signs: both +0.0 and -0.0 sanitize to positive zero.
        assert_eq!(sqrt_f32(0.0).to_bits(), 0);
        assert_eq!(sqrt_f32(-0.0).to_bits(), 0);
        assert_eq!(portable_sqrt_f32(0.0).to_bits(), 0);
        assert_eq!(portable_sqrt_f32(-0.0).to_bits(), 0);
    }

    #[test]
    fn sqrt_f32_output_stays_within_documented_range() {
        // Output must track the reference within 0.1% everywhere.
        for x in [f32::MIN_POSITIVE, 1.0, 2.0, 0.25, 16.0, 1.0e10, f32::MAX] {
            let s = sqrt_f32(x);
            let reference = x.sqrt();
            assert!(s <= reference * 1.001_f32 + 1.0e-30_f32, "input {x:e}");
            assert!(s >= reference * 0.999_f32, "input {x:e}");
        }
    }
}
