//! Shared compile-time windowed-sinc kernels.

pub(crate) const TAPS: usize = 32;
pub(crate) const PHASES: usize = 64;
pub(crate) type Kernel = [[f32; TAPS]; PHASES + 1];

// These cutoffs are fractions of the chip's Nyquist. The downsampler
// selects a band at or below 0.85 of the host's Nyquist for transition room.
const DOWN_CUTOFFS: [f32; 16] = [
    0.075, 0.125, 0.1875, 0.25, 0.3125, 0.375, 0.4375, 0.475, 0.5, 0.55, 0.60, 0.65,
    0.70, 0.75, 0.80, 0.825,
];
pub(crate) static UPSAMPLE: Kernel = make_kernel(0.9);
static DOWNSAMPLE: [Kernel; DOWN_CUTOFFS.len()] = downsample_kernels();

const fn downsample_kernels() -> [Kernel; DOWN_CUTOFFS.len()] {
    let mut banks = [[[0.0; TAPS]; PHASES + 1]; DOWN_CUTOFFS.len()];
    let mut i = 0;
    while i < DOWN_CUTOFFS.len() {
        banks[i] = make_kernel(DOWN_CUTOFFS[i]);
        i += 1;
    }
    banks
}

pub(crate) fn output_kernel(chip: f32, host: f32) -> &'static Kernel {
    if chip < host {
        &UPSAMPLE
    } else {
        let cutoff = 0.85 * (host / chip);
        let band = DOWN_CUTOFFS.iter().rposition(|&f| f <= cutoff).unwrap_or(0);
        &DOWNSAMPLE[band]
    }
}

const fn sine_turns(turns: f32) -> f32 {
    let wrapped = turns - (turns as i32) as f32;
    let wrapped = if wrapped < 0.0 { wrapped + 1.0 } else { wrapped };
    crate::voice::sine_cycle(wrapped)
}

// Blackman-windowed sinc with fractional phases normalized to unity at DC.
const fn make_kernel(cutoff: f32) -> Kernel {
    let mut table = [[0.0; TAPS]; PHASES + 1];
    let mut p = 0;
    while p <= PHASES {
        let fraction = p as f32 / PHASES as f32;
        let mut sum = 0.0;
        let mut k = 0;
        while k < TAPS {
            // Distance from the output instant (half the kernel behind the
            // newest, plus the fraction) to the tap k samples back.
            let d = k as f32 - (TAPS / 2) as f32 + fraction;
            let x = cutoff * d;
            let sinc = if x == 0.0 || (x > -1.0e-6 && x < 1.0e-6) {
                1.0
            } else {
                sine_turns(0.5 * x) / (core::f32::consts::PI * x)
            };
            let w = d / (TAPS / 2) as f32;
            let window = if w <= -1.0 || w >= 1.0 {
                0.0
            } else {
                0.42 + 0.5 * sine_turns(0.5 * w + 0.25) + 0.08 * sine_turns(w + 0.25)
            };
            table[p][k] = sinc * window;
            sum += sinc * window;
            k += 1;
        }
        k = 0;
        while k < TAPS {
            table[p][k] /= sum;
            k += 1;
        }
        p += 1;
    }
    table
}

#[cfg(test)]
pub(crate) fn kernel_table_bytes() -> usize {
    core::mem::size_of_val(&UPSAMPLE) + core::mem::size_of_val(&DOWNSAMPLE)
}

#[cfg(test)]
mod tests {
    use super::{kernel_table_bytes, make_kernel, output_kernel, DOWN_CUTOFFS, DOWNSAMPLE, PHASES, TAPS, UPSAMPLE};

    const ROW_SUM_TOLERANCE: f32 = 1.0e-4;
    const TAP_BOUNDS: f32 = 4.0;

    fn row_sums(kernel: &[[f32; TAPS]; PHASES + 1]) -> impl Iterator<Item = f32> + '_ {
        kernel.iter().map(|row| row.iter().sum::<f32>())
    }

    #[test]
    fn kernel_shape_is_phases_plus_one_rows_of_taps() {
        assert_eq!(UPSAMPLE.len(), PHASES + 1);
        assert_eq!(UPSAMPLE[0].len(), TAPS);
        assert_eq!(DOWNSAMPLE.len(), DOWN_CUTOFFS.len());
        for kernel in DOWNSAMPLE.iter() {
            assert_eq!(kernel.len(), PHASES + 1);
            assert!(kernel.iter().all(|row| row.len() == TAPS));
        }
    }

    #[test]
    fn kernels_rebuild_identically_from_their_cutoffs() {
        assert_eq!(UPSAMPLE, make_kernel(0.9));
        for (index, &cutoff) in DOWN_CUTOFFS.iter().enumerate() {
            assert_eq!(DOWNSAMPLE[index], make_kernel(cutoff), "band {index}");
        }
    }

    #[test]
    fn downsample_cutoffs_are_strictly_increasing() {
        assert!(!DOWN_CUTOFFS.is_empty());
        for pair in DOWN_CUTOFFS.windows(2) {
            assert!(pair[0] < pair[1], "cutoffs not strictly increasing: {pair:?}");
        }
    }

    #[test]
    fn every_phase_row_sums_to_unity() {
        for (name, kernel) in std::iter::once(("upsample", &UPSAMPLE))
            .chain(DOWNSAMPLE.iter().map(|k| ("downsample", k)))
        {
            for (phase, sum) in row_sums(kernel).enumerate() {
                assert!(
                    (sum - 1.0).abs() <= ROW_SUM_TOLERANCE,
                    "{name} phase {phase} sum {sum}"
                );
            }
        }
    }

    #[test]
    fn kernel_taps_are_finite_and_bounded() {
        for kernel in std::iter::once(&UPSAMPLE).chain(DOWNSAMPLE.iter()) {
            for row in kernel.iter() {
                for &tap in row.iter() {
                    assert!(tap.is_finite(), "non-finite tap {tap}");
                    assert!(tap.abs() <= TAP_BOUNDS, "tap {tap} out of range");
                }
            }
        }
    }

    #[test]
    fn make_kernel_with_zero_and_unit_cutoff_is_finite_and_normalized() {
        for cutoff in [0.0, 0.25, 1.0] {
            let kernel = make_kernel(cutoff);
            for (phase, sum) in row_sums(&kernel).enumerate() {
                assert!(
                    (sum - 1.0).abs() <= ROW_SUM_TOLERANCE,
                    "cutoff {cutoff} phase {phase} sum {sum}"
                );
                for &tap in kernel[phase].iter() {
                    assert!(tap.is_finite(), "cutoff {cutoff} tap {tap}");
                }
            }
        }
    }

    #[test]
    fn output_kernel_selects_upsample_when_chip_is_below_host() {
        assert!(core::ptr::eq(output_kernel(1.0, 2.0), &UPSAMPLE));
        assert!(core::ptr::eq(output_kernel(0.0, 1.0), &UPSAMPLE));
        assert!(core::ptr::eq(output_kernel(-1.0, 1.0), &UPSAMPLE));
        assert!(core::ptr::eq(output_kernel(1.0, f32::INFINITY), &UPSAMPLE));
    }

    #[test]
    fn output_kernel_selects_downsample_when_chip_is_at_or_above_host() {
        assert!(core::ptr::eq(output_kernel(1.0, 1.0), &DOWNSAMPLE[15]));
        assert!(core::ptr::eq(output_kernel(2.0, 1.0), &DOWNSAMPLE[5]));
        assert!(core::ptr::eq(output_kernel(100.0, 1.0), &DOWNSAMPLE[0]));
    }

    #[test]
    fn output_kernel_falls_back_to_lowest_band_for_degenerate_inputs() {
        for (chip, host) in [
            (0.0, 0.0),
            (1.0, 0.0),
            (1.0, -1.0),
            (f32::INFINITY, 1.0),
            (1.0, f32::NEG_INFINITY),
            (f32::NAN, 1.0),
            (1.0, f32::NAN),
        ] {
            assert!(
                core::ptr::eq(output_kernel(chip, host), &DOWNSAMPLE[0]),
                "chip {chip} host {host}"
            );
        }
    }

    #[test]
    fn output_kernel_is_deterministic_for_same_inputs() {
        for (chip, host) in [
            (1.0, 1.0),
            (48_000.0, 48_000.0),
            (96_000.0, 48_000.0),
            (1.0, f32::NAN),
            (f32::NAN, f32::NAN),
        ] {
            assert!(core::ptr::eq(output_kernel(chip, host), output_kernel(chip, host)));
        }
    }

    #[test]
    fn kernel_table_bytes_matches_static_table_size() {
        assert_eq!(kernel_table_bytes(), core::mem::size_of_val(&UPSAMPLE) + core::mem::size_of_val(&DOWNSAMPLE));
        assert_eq!(kernel_table_bytes(), 141_440);
    }
}
