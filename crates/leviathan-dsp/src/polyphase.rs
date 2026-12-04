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
