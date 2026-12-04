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
}
