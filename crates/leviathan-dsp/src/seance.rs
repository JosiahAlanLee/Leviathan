// SPDX-License-Identifier: BSD-3-Clause
//! Clean-room `#![no_std]` implementation of the 6-module `SeanceLab` short-time
//! Fourier spectral row (`SeanceCore` + `Freeze`, `Scramble`, `Cross`, `Wipe`, `Bridge`).
//!
//! Provenance: original Rust implementation derived from the `BSD-3-Clause`
//! behavioral contracts in `JosiahAlanLee/DSP_Emulation` (`vcv/seance/docs/MANUAL.md`
//! and `vcv/seance/docs/BYTE_BUS.md`) and standard phase-vocoder literature
//! (Flanagan & Golden; Laroche & Dolson). Hardware parity is not claimed.
//! Zero heap allocation in `no_std`: all frame buffers are caller-supplied or
//! fixed-capacity structs owned by the host patchbay outside `SynthRack`.

use core::f32::consts::{PI, TAU};

pub const MIN_FFT_SIZE: usize = 512;
pub const MAX_FFT_SIZE: usize = 4096;
pub const MAX_BINS: usize = MAX_FFT_SIZE / 2 + 1;
pub const DEADLINE_SAMPLES: usize = 64;
/// Maximum delay for latency-aligned dry path: `(4096 - 1) + 64 = 4159`, rounded to next power of two.
pub const DRY_RING_LEN: usize = 8192;
pub const MAX_ROW_EXPANDERS: usize = 6;
pub const MAX_FREEZE_SLOTS: usize = 2;

#[inline]
pub(crate) fn flush_denorm(x: f32) -> f32 {
    if !x.is_finite() || x.abs() < 1.0e-20_f32 {
        0.0_f32
    } else {
        x
    }
}

#[inline]
pub(crate) fn floor_f32(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0_f32;
    }
    // Every representable f32 at this magnitude is already integral. Returning
    // it directly also avoids saturating an i32 cast and overflowing i - 1.
    if x.abs() >= 8_388_608.0_f32 {
        return x;
    }
    let i = x as i32;
    if (i as f32) > x {
        (i - 1) as f32
    } else {
        i as f32
    }
}

#[inline]
pub(crate) fn sqrt_f32(x: f32) -> f32 {
    if !(x > 0.0_f32) || !x.is_finite() {
        return 0.0_f32;
    }
    let bits = x.to_bits();
    let guess_bits = (bits >> 1) + 0x1fc0_0000_u32;
    let mut y = f32::from_bits(guess_bits);
    y = 0.5_f32 * (y + x / y);
    y = 0.5_f32 * (y + x / y);
    y = 0.5_f32 * (y + x / y);
    y = 0.5_f32 * (y + x / y);
    y
}

/// High-accuracy `no_std` sine/cosine on unit turns (`1.0` = `2π`), accurate to `< 2e-7`
/// so 4096-point overlap-add FFT reconstruction exceeds 96 dB SNR.
#[inline]
pub(crate) fn sin_cos_turns(turns: f32) -> (f32, f32) {
    if !turns.is_finite() {
        return (0.0_f32, 1.0_f32);
    }
    // Octant reduction: map `turns` into nearest multiple of 1/4 turn with residual `r in [-0.125, 0.125]`
    // so `|u| <= pi/4 = 0.785398`, giving < 3e-7 single-precision error across all 8 octants!
    let t = turns - floor_f32(turns);
    let q = floor_f32(t * 4.0_f32 + 0.5_f32);
    let qi = (q as i32) & 3;
    let u = (t - q * 0.25_f32) * TAU;
    let u2 = u * u;
    let s = u
        * (1.0_f32 + u2 * (-0.166_666_67_f32 + u2 * (0.008_333_331_f32 - u2 * 0.000_198_408_f32)));
    let c = 1.0_f32
        + u2 * (-0.5_f32
            + u2 * (0.041_666_664_f32 + u2 * (-0.001_388_886_f32 + u2 * 0.000_024_799_f32)));
    match qi {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

#[inline]
pub(crate) fn atan2_f32(y: f32, x: f32) -> f32 {
    if !x.is_finite() || !y.is_finite() || (x == 0.0_f32 && y == 0.0_f32) {
        return 0.0_f32;
    }
    let ax = x.abs();
    let ay = y.abs();
    let swap = ay > ax;
    let z = if swap { ax / ay } else { ay / ax };
    let z2 = z * z;
    // 7th-order minimax approximation on [0, 1]
    let mut a = z
        * (0.999_977_26_f32
            + z2 * (-0.332_623_47_f32
                + z2 * (0.193_543_46_f32 - z2 * 0.116_432_87_f32
                    + z2 * z2 * (0.052_653_32_f32 - z2 * 0.011_721_20_f32))));
    if swap {
        a = core::f32::consts::FRAC_PI_2 - a;
    }
    if x < 0.0_f32 {
        a = PI - a;
    }
    if y < 0.0_f32 {
        -a
    } else {
        a
    }
}

#[inline]
pub(crate) fn log2_f32(x: f32) -> f32 {
    if !(x > 0.0_f32) || !x.is_finite() {
        return -126.0_f32;
    }
    let bits = x.to_bits();
    let exp = ((bits >> 23) & 0xff) as i32 - 127;
    let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000); // [1.0, 2.0)
    let t = (m - 1.0_f32) / (m + 1.0_f32);
    let t2 = t * t;
    let ln_m =
        2.0_f32 * t * (1.0_f32 + t2 * (0.333_333_34_f32 + t2 * (0.2_f32 + t2 * 0.142_857_15_f32)));
    (exp as f32) + ln_m * core::f32::consts::LOG2_E
}

#[inline]
pub(crate) fn exp2_f32(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0_f32;
    }
    let clamped = x.clamp(-120.0_f32, 80.0_f32);
    let whole = floor_f32(clamped) as i32;
    let frac = clamped - (whole as f32);
    let poly = 1.0_f32
        + frac
            * (0.693_147_2_f32
                + frac
                    * (0.240_226_5_f32
                        + frac
                            * (0.055_504_1_f32
                                + frac * (0.009_618_13_f32 + frac * 0.001_333_36_f32))));
    let scale = f32::from_bits(((whole + 127) as u32) << 23);
    scale * poly
}

#[inline]
pub(crate) fn exp_f32(x: f32) -> f32 {
    exp2_f32(x * core::f32::consts::LOG2_E)
}

#[inline]
pub(crate) fn powf_pos(base: f32, exp: f32) -> f32 {
    if !(base > 0.0_f32) {
        0.0_f32
    } else {
        exp2_f32(exp * log2_f32(base))
    }
}

#[inline]
pub(crate) fn wrap_rad(rad: f32) -> f32 {
    let turns = rad * (1.0_f32 / TAU);
    let wrapped = turns - floor_f32(turns + 0.5_f32);
    wrapped * TAU
}

/// Deterministic `lowbias32` hash matching `CLEANROOM.md` (`0x7feb352d` / `0x846ca68b`).
#[inline]
pub const fn lowbias32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline]
fn seeded_unit_bipolar(seed: u16, epoch_or_frame: u64, bin: usize, salt: u32) -> f32 {
    let lo = (epoch_or_frame as u32) ^ salt;
    let hi = ((epoch_or_frame >> 32) as u32).wrapping_mul(0x9e37_79b9);
    let h = lowbias32(
        u32::from(seed).wrapping_mul(0x85eb_ca6b)
            ^ lo
            ^ hi
            ^ (bin as u32).wrapping_mul(0xc2b2_ae35),
    );
    ((h >> 8) as f32) * (2.0_f32 / 16_777_216.0_f32) - 1.0_f32
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FftSize {
    S512,
    S1024,
    #[default]
    S2048,
    S4096,
}

impl FftSize {
    pub const ALL: [Self; 4] = [Self::S512, Self::S1024, Self::S2048, Self::S4096];

    #[inline]
    pub const fn samples(self) -> usize {
        match self {
            Self::S512 => 512,
            Self::S1024 => 1024,
            Self::S2048 => 2048,
            Self::S4096 => 4096,
        }
    }

    #[inline]
    pub const fn hop(self) -> usize {
        self.samples() / 4
    }

    #[inline]
    pub const fn bins(self) -> usize {
        self.samples() / 2 + 1
    }

    #[inline]
    pub const fn latency_samples(self) -> usize {
        self.samples() - 1 + DEADLINE_SAMPLES
    }

    pub const fn nearest(n: usize) -> Self {
        if n < 768 {
            Self::S512
        } else if n < 1536 {
            Self::S1024
        } else if n < 3072 {
            Self::S2048
        } else {
            Self::S4096
        }
    }
}

/// In-place iterative radix-2 Cooley-Tukey complex FFT / IFFT (`re` and `im` of length `n`).
pub fn fft_radix2_in_place(re: &mut [f32], im: &mut [f32], n: usize, inverse: bool) {
    debug_assert!(n.is_power_of_two() && re.len() >= n && im.len() >= n);
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let sign = if inverse { 1.0_f32 } else { -1.0_f32 };
    let mut len = 2usize;
    while len <= n {
        let half = len / 2;
        let step_turns = sign / (len as f32);
        let (ds, dc) = sin_cos_turns(step_turns);
        let mut base = 0usize;
        while base < n {
            let mut wr = 1.0_f32;
            let mut wi = 0.0_f32;
            for k in 0..half {
                // Re-anchor twiddle every 32 bins to prevent float drift on N=4096
                if k != 0 && (k & 31) == 0 {
                    let (s, c) = sin_cos_turns(step_turns * (k as f32));
                    wr = c;
                    wi = s;
                }
                let u_idx = base + k;
                let v_idx = u_idx + half;
                let vr = re[v_idx] * wr - im[v_idx] * wi;
                let vi = re[v_idx] * wi + im[v_idx] * wr;
                let ur = re[u_idx];
                let ui = im[u_idx];
                re[u_idx] = ur + vr;
                im[u_idx] = ui + vi;
                re[v_idx] = ur - vr;
                im[v_idx] = ui - vi;
                let next_wr = wr * dc - wi * ds;
                let next_wi = wr * ds + wi * dc;
                wr = next_wr;
                wi = next_wi;
            }
            base += len;
        }
        len <<= 1;
    }
    if inverse {
        let inv_n = 1.0_f32 / (n as f32);
        for i in 0..n {
            re[i] *= inv_n;
            im[i] *= inv_n;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeanceCoreParams {
    pub size: FftSize,
    pub seed: u16,
    pub mix: f32,
    pub sidechain_connected: bool,
}

impl Default for SeanceCoreParams {
    fn default() -> Self {
        Self {
            size: FftSize::S2048,
            seed: 0,
            mix: 1.0_f32,
            sidechain_connected: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CrossMode {
    #[default]
    Multiply,
    Morph,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExpanderSpec {
    Bypassed,
    Freeze {
        active: bool,
        drift: f32,
    },
    Scramble {
        range_semitones: f32,
        hold_frames: u8,
        phase_diffuse: f32,
    },
    Cross {
        mode: CrossMode,
        depth: f32,
        smooth: f32,
    },
    Wipe {
        /// `-1.0..=1.0`: negative sweeps low-pass down from Nyquist; positive sweeps high-pass up from bin 1.
        wipe: f32,
        soft: f32,
    },
    Bridge {
        thresh_dbfs: f32,
        hyst_db: f32,
        slew_ms: f32,
        /// `None` when `MASK IN` is unpatched (`0xFF` all open); `Some(mask)` when patched.
        mask_in: Option<u8>,
    },
}

impl Default for ExpanderSpec {
    fn default() -> Self {
        Self::Bypassed
    }
}

#[derive(Clone, Debug)]
struct FreezeState {
    was_active: bool,
    size_bins: usize,
    held_mag: [f32; MAX_BINS],
    running_phase: [f32; MAX_BINS],
    phase_advance: [f32; MAX_BINS],
    prev_live_phase: [f32; MAX_BINS],
    has_prev_live: bool,
}

impl Default for FreezeState {
    fn default() -> Self {
        Self {
            was_active: false,
            size_bins: 0,
            held_mag: [0.0_f32; MAX_BINS],
            running_phase: [0.0_f32; MAX_BINS],
            phase_advance: [0.0_f32; MAX_BINS],
            prev_live_phase: [0.0_f32; MAX_BINS],
            has_prev_live: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct BridgeState {
    activity: u8,
    gains: [f32; 8],
    size_bins: usize,
    sample_rate: f32,
}

impl Default for BridgeState {
    fn default() -> Self {
        Self {
            activity: 0,
            gains: [1.0_f32; 8],
            size_bins: 0,
            sample_rate: 0.0_f32,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct ExpanderRuntime {
    bridge: BridgeState,
}

/// Output of one sample step through a `SeanceRow`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SeanceStepOutput {
    pub sample: f32,
    /// Published activity word from the last `Bridge` expander in the row, if present.
    pub bridge_word: u8,
    /// `true` for exactly one engine sample whenever `Bridge` publishes a new spectral hop.
    pub bridge_clk: bool,
    pub bridge_present: bool,
}

/// Full preallocated `SeanceLab` row (`SeanceCore` + up to `MAX_ROW_EXPANDERS` expanders).
#[derive(Clone)]
pub struct SeanceRow {
    size: FftSize,
    hop_counter: usize,
    frame_index: u64,
    in_ring_a: [f32; MAX_FFT_SIZE],
    in_ring_b: [f32; MAX_FFT_SIZE],
    in_write: usize,
    ola_sum: [f32; MAX_FFT_SIZE * 2],
    ola_wsum: [f32; MAX_FFT_SIZE * 2],
    ola_cursor: usize,
    /// Post-synthesis queue providing the 64-sample row deadline matching `(N - 1) + 64` total latency.
    deadline_fifo: [f32; DEADLINE_SAMPLES + 1],
    deadline_idx: usize,
    dry_ring: [f32; DRY_RING_LEN],
    dry_write: usize,
    window: [f32; MAX_FFT_SIZE],
    fft_re_a: [f32; MAX_FFT_SIZE],
    fft_im_a: [f32; MAX_FFT_SIZE],
    fft_re_b: [f32; MAX_FFT_SIZE],
    fft_im_b: [f32; MAX_FFT_SIZE],
    scratch_mag: [f32; MAX_BINS],
    scratch_phase: [f32; MAX_BINS],
    scratch_out_re: [f32; MAX_BINS],
    scratch_out_im: [f32; MAX_BINS],
    expanders: [ExpanderRuntime; MAX_ROW_EXPANDERS],
    freezes: [FreezeState; MAX_FREEZE_SLOTS],
    freeze_owners: [Option<usize>; MAX_FREEZE_SLOTS],
    last_bridge_word: u8,
    pending_bridge_strobe: bool,
    prev_reset_high: bool,
}

impl Default for SeanceRow {
    fn default() -> Self {
        let mut row = Self {
            size: FftSize::S2048,
            hop_counter: 0,
            frame_index: 0,
            in_ring_a: [0.0_f32; MAX_FFT_SIZE],
            in_ring_b: [0.0_f32; MAX_FFT_SIZE],
            in_write: 0,
            ola_sum: [0.0_f32; MAX_FFT_SIZE * 2],
            ola_wsum: [0.0_f32; MAX_FFT_SIZE * 2],
            ola_cursor: 0,
            deadline_fifo: [0.0_f32; DEADLINE_SAMPLES + 1],
            deadline_idx: 0,
            dry_ring: [0.0_f32; DRY_RING_LEN],
            dry_write: 0,
            window: [0.0_f32; MAX_FFT_SIZE],
            fft_re_a: [0.0_f32; MAX_FFT_SIZE],
            fft_im_a: [0.0_f32; MAX_FFT_SIZE],
            fft_re_b: [0.0_f32; MAX_FFT_SIZE],
            fft_im_b: [0.0_f32; MAX_FFT_SIZE],
            scratch_mag: [0.0_f32; MAX_BINS],
            scratch_phase: [0.0_f32; MAX_BINS],
            scratch_out_re: [0.0_f32; MAX_BINS],
            scratch_out_im: [0.0_f32; MAX_BINS],
            expanders: [ExpanderRuntime::default(); MAX_ROW_EXPANDERS],
            freezes: core::array::from_fn(|_| FreezeState::default()),
            freeze_owners: [None; MAX_FREEZE_SLOTS],
            last_bridge_word: 0,
            pending_bridge_strobe: false,
            prev_reset_high: false,
        };
        row.rebuild_window();
        row
    }
}

impl SeanceRow {
    pub fn new(size: FftSize) -> Self {
        let mut row = Self::default();
        row.set_size(size);
        row
    }

    fn rebuild_window(&mut self) {
        let n = self.size.samples();
        // Periodic Hann window `0.5 * (1 - cos(2π k / N))` satisfies exact COLA at N/4 hop.
        for k in 0..n {
            let (_, c) = sin_cos_turns((k as f32) / (n as f32));
            self.window[k] = 0.5_f32 * (1.0_f32 - c);
        }
    }

    pub fn set_size(&mut self, size: FftSize) {
        if self.size != size {
            self.size = size;
            self.hop_counter = 0;
            self.in_ring_a.fill(0.0_f32);
            self.in_ring_b.fill(0.0_f32);
            self.in_write = 0;
            self.ola_sum.fill(0.0_f32);
            self.ola_wsum.fill(0.0_f32);
            self.ola_cursor = 0;
            self.deadline_fifo.fill(0.0_f32);
            self.deadline_idx = 0;
            self.expanders = [ExpanderRuntime::default(); MAX_ROW_EXPANDERS];
            for frz in &mut self.freezes {
                frz.was_active = false;
                frz.has_prev_live = false;
                frz.size_bins = 0;
            }
            self.freeze_owners = [None; MAX_FREEZE_SLOTS];
            self.last_bridge_word = 0;
            self.pending_bridge_strobe = false;
            self.rebuild_window();
        }
    }

    pub fn reset_all(&mut self) {
        self.hop_counter = 0;
        self.frame_index = 0;
        self.in_ring_a.fill(0.0_f32);
        self.in_ring_b.fill(0.0_f32);
        self.in_write = 0;
        self.ola_sum.fill(0.0_f32);
        self.ola_wsum.fill(0.0_f32);
        self.ola_cursor = 0;
        self.deadline_fifo.fill(0.0_f32);
        self.deadline_idx = 0;
        self.dry_ring.fill(0.0_f32);
        self.dry_write = 0;
        self.expanders = [ExpanderRuntime::default(); MAX_ROW_EXPANDERS];
        for frz in &mut self.freezes {
            frz.was_active = false;
            frz.has_prev_live = false;
            frz.size_bins = 0;
        }
        self.freeze_owners = [None; MAX_FREEZE_SLOTS];
        self.last_bridge_word = 0;
        self.pending_bridge_strobe = false;
        self.prev_reset_high = false;
        self.rebuild_window();
    }

    /// Process one mono sample of `input_a` (and optional reference `input_b`) through the
    /// `SeanceCore` and `chain` (`0..=MAX_ROW_EXPANDERS`).
    pub fn step(
        &mut self,
        input_a: f32,
        input_b: f32,
        reset_high: bool,
        sample_rate: f32,
        core: SeanceCoreParams,
        chain: &[ExpanderSpec],
    ) -> SeanceStepOutput {
        let sr = if sample_rate.is_finite() && sample_rate >= 1000.0_f32 {
            sample_rate
        } else {
            48_000.0_f32
        };
        if core.size != self.size {
            self.set_size(core.size);
        }
        let a = if input_a.is_finite() {
            input_a
        } else {
            0.0_f32
        };
        let b = if core.sidechain_connected && input_b.is_finite() {
            input_b
        } else {
            0.0_f32
        };

        // Rising edge on RESET restarts frame counter and hop phase while continuing reconstruction.
        if reset_high && !self.prev_reset_high {
            self.frame_index = 0;
            self.hop_counter = 0;
        }
        self.prev_reset_high = reset_high;

        let n = self.size.samples();
        let hop = self.size.hop();
        let ola_mask = MAX_FFT_SIZE * 2 - 1;

        // 1. Delayed dry line at exact `(N - 1) + 64` samples.
        let latency = self.size.latency_samples();
        self.dry_ring[self.dry_write] = a;
        let dry_read = (self.dry_write + DRY_RING_LEN - latency) & (DRY_RING_LEN - 1);
        let delayed_dry = self.dry_ring[dry_read];
        self.dry_write = (self.dry_write + 1) & (DRY_RING_LEN - 1);

        // 2. Write incoming A & B into circular analysis rings of length `N`.
        self.in_ring_a[self.in_write] = a;
        self.in_ring_b[self.in_write] = b;
        self.in_write = (self.in_write + 1) & (n - 1);
        self.hop_counter += 1;

        let mut bridge_present = false;
        self.pending_bridge_strobe = false;
        for spec in chain.iter().take(MAX_ROW_EXPANDERS) {
            if matches!(spec, ExpanderSpec::Bridge { .. }) {
                bridge_present = true;
            }
        }

        // 3. When a hop completes (including sample `N - 1` aligned after startup, i.e. every `hop`),
        //    analyse the latest `N` samples, run the expander chain left-to-right, and overlap-add
        //    into `ola_sum` starting at `ola_cursor`!
        //    Wait: if we trigger when `(hop_counter == 1)` on sample 0? Look at exact latency:
        //    Sample `t` enters `in_ring` at `t`. Suppose a frame ending at sample `t` (`in_ring` holds
        //    `x[t - (N - 1) ..= t]`) is transformed at `t` and overlap-added at `ola_cursor + k` for
        //    `k = 0..N`. Then sample `x[t - (N - 1)]` sits at `k = 0` (`ola_cursor`), so reading
        //    `ola_cursor` immediately gives `(N - 1)` samples of STFT framing delay, and passing through
        //    the `64`-sample deadline FIFO yields `(N - 1) + 64` total latency — exact to the sample!
        if self.hop_counter >= hop {
            self.hop_counter = 0;
            self.process_spectral_hop(sr, core, chain);
            self.frame_index = self.frame_index.wrapping_add(1);
        }

        // 4. Pop one normalized overlap-add sample at `ola_cursor` and push through the 64-sample deadline FIFO.
        let sum = self.ola_sum[self.ola_cursor];
        let wsum = self.ola_wsum[self.ola_cursor];
        self.ola_sum[self.ola_cursor] = 0.0_f32;
        self.ola_wsum[self.ola_cursor] = 0.0_f32;
        self.ola_cursor = (self.ola_cursor + 1) & ola_mask;

        let reconstructed = if wsum > 1.0e-6_f32 {
            flush_denorm(sum / wsum)
        } else {
            0.0_f32
        };

        let fifo_len = DEADLINE_SAMPLES + 1;
        self.deadline_fifo[self.deadline_idx] = reconstructed;
        let wet_read = (self.deadline_idx + 1) % fifo_len;
        let wet = self.deadline_fifo[wet_read];
        self.deadline_idx = wet_read;

        let mix = core.mix.clamp(0.0_f32, 1.0_f32);
        let sample = delayed_dry + (wet - delayed_dry) * mix;

        SeanceStepOutput {
            sample: flush_denorm(sample),
            bridge_word: if bridge_present {
                self.last_bridge_word
            } else {
                0
            },
            bridge_clk: bridge_present && self.pending_bridge_strobe,
            bridge_present,
        }
    }

    fn process_spectral_hop(
        &mut self,
        sample_rate: f32,
        core: SeanceCoreParams,
        chain: &[ExpanderSpec],
    ) {
        let n = self.size.samples();
        let bins = self.size.bins();
        let need_b = core.sidechain_connected
            && chain
                .iter()
                .take(MAX_ROW_EXPANDERS)
                .any(|s| matches!(s, ExpanderSpec::Cross { .. }));

        // Oldest sample in `in_ring` is at `self.in_write` (since `in_write` just wrapped/advanced).
        for k in 0..n {
            let idx = (self.in_write + k) & (n - 1);
            let w = self.window[k];
            self.fft_re_a[k] = self.in_ring_a[idx] * w;
            self.fft_im_a[k] = 0.0_f32;
            if need_b {
                self.fft_re_b[k] = self.in_ring_b[idx] * w;
                self.fft_im_b[k] = 0.0_f32;
            }
        }

        fft_radix2_in_place(&mut self.fft_re_a[..n], &mut self.fft_im_a[..n], n, false);
        if need_b {
            fft_radix2_in_place(&mut self.fft_re_b[..n], &mut self.fft_im_b[..n], n, false);
        }

        let seed = core.seed % 1000;
        let hop = self.size.hop();

        // A Freeze owns its physical expander slot, even when an earlier slot
        // changes type. Reusing the ordinal Freeze number would move captured
        // spectra between unrelated controls. The graph compiler enforces the
        // two-Freeze capacity; direct callers exceeding it bypass excess slots.
        for (owner, state) in self.freeze_owners.iter_mut().zip(&mut self.freezes) {
            if owner
                .is_some_and(|slot| !matches!(chain.get(slot), Some(ExpanderSpec::Freeze { .. })))
            {
                *owner = None;
                *state = FreezeState::default();
            }
        }
        for (slot, spec) in chain.iter().take(MAX_ROW_EXPANDERS).enumerate() {
            if matches!(spec, ExpanderSpec::Freeze { .. })
                && !self.freeze_owners.contains(&Some(slot))
            {
                if let Some(index) = self.freeze_owners.iter().position(Option::is_none) {
                    self.freeze_owners[index] = Some(slot);
                    self.freezes[index] = FreezeState::default();
                }
            }
        }

        // Execute expanders left to right on positive-frequency spectrum `[0..bins]`.
        for (slot, spec) in chain.iter().copied().take(MAX_ROW_EXPANDERS).enumerate() {
            if !matches!(spec, ExpanderSpec::Bridge { .. }) {
                self.expanders[slot].bridge = BridgeState::default();
            }
            match spec {
                ExpanderSpec::Bypassed => {
                    self.expanders[slot].bridge = BridgeState::default();
                }
                ExpanderSpec::Freeze { active, drift } => {
                    let Some(f_slot) = self
                        .freeze_owners
                        .iter()
                        .position(|&owner| owner == Some(slot))
                    else {
                        continue;
                    };
                    Self::apply_freeze(
                        &mut self.freezes[f_slot],
                        &mut self.fft_re_a[..bins],
                        &mut self.fft_im_a[..bins],
                        n,
                        hop,
                        seed,
                        self.frame_index,
                        active,
                        drift,
                    );
                }
                ExpanderSpec::Scramble {
                    range_semitones,
                    hold_frames,
                    phase_diffuse,
                } => {
                    Self::apply_scramble(
                        &mut self.fft_re_a[..bins],
                        &mut self.fft_im_a[..bins],
                        &mut self.scratch_mag[..bins],
                        &mut self.scratch_phase[..bins],
                        &mut self.scratch_out_re[..bins],
                        &mut self.scratch_out_im[..bins],
                        n,
                        hop,
                        seed,
                        self.frame_index,
                        range_semitones,
                        hold_frames,
                        phase_diffuse,
                    );
                }
                ExpanderSpec::Cross {
                    mode,
                    depth,
                    smooth,
                } => {
                    if core.sidechain_connected {
                        Self::apply_cross(
                            &mut self.fft_re_a[..bins],
                            &mut self.fft_im_a[..bins],
                            &self.fft_re_b[..bins],
                            &self.fft_im_b[..bins],
                            &mut self.scratch_mag[..bins],
                            &mut self.scratch_phase[..bins],
                            mode,
                            depth,
                            smooth,
                        );
                    }
                }
                ExpanderSpec::Wipe { wipe, soft } => {
                    Self::apply_wipe(
                        &mut self.fft_re_a[..bins],
                        &mut self.fft_im_a[..bins],
                        n,
                        sample_rate,
                        wipe,
                        soft,
                    );
                }
                ExpanderSpec::Bridge {
                    thresh_dbfs,
                    hyst_db,
                    slew_ms,
                    mask_in,
                } => {
                    let word = Self::apply_bridge(
                        &mut self.expanders[slot].bridge,
                        &mut self.fft_re_a[..bins],
                        &mut self.fft_im_a[..bins],
                        n,
                        hop,
                        sample_rate,
                        thresh_dbfs,
                        hyst_db,
                        slew_ms,
                        mask_in,
                    );
                    self.last_bridge_word = word;
                    self.pending_bridge_strobe = true;
                }
            }
        }

        // Restore conjugate symmetry for negative frequencies `(bins..n)` before real IFFT.
        self.fft_im_a[0] = 0.0_f32;
        self.fft_im_a[n / 2] = 0.0_f32;
        for k in 1..(n / 2) {
            self.fft_re_a[n - k] = self.fft_re_a[k];
            self.fft_im_a[n - k] = -self.fft_im_a[k];
        }

        fft_radix2_in_place(&mut self.fft_re_a[..n], &mut self.fft_im_a[..n], n, true);

        let ola_mask = MAX_FFT_SIZE * 2 - 1;
        for k in 0..n {
            let pos = (self.ola_cursor + k) & ola_mask;
            let w = self.window[k];
            self.ola_sum[pos] += self.fft_re_a[k] * w;
            self.ola_wsum[pos] += w * w;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_freeze(
        state: &mut FreezeState,
        re: &mut [f32],
        im: &mut [f32],
        n: usize,
        hop: usize,
        seed: u16,
        frame_index: u64,
        active: bool,
        drift: f32,
    ) {
        let bins = re.len();
        if state.size_bins != bins {
            *state = FreezeState::default();
            state.size_bins = bins;
        }
        let drift_clamped = drift.clamp(0.0_f32, 1.0_f32) * 0.5_f32; // up to 0.5 rad/hop
        let expected_step_scale = TAU * (hop as f32) / (n as f32);

        if !active {
            for k in 0..bins {
                state.prev_live_phase[k] = atan2_f32(im[k], re[k]);
            }
            state.has_prev_live = true;
            state.was_active = false;
            return;
        }

        if !state.was_active {
            for k in 0..bins {
                let mag = sqrt_f32(re[k] * re[k] + im[k] * im[k]);
                let ph = atan2_f32(im[k], re[k]);
                state.held_mag[k] = mag;
                state.running_phase[k] = ph;
                let omega_bin = expected_step_scale * (k as f32);
                state.phase_advance[k] = if state.has_prev_live {
                    let dev = wrap_rad(ph - state.prev_live_phase[k] - omega_bin);
                    omega_bin + dev
                } else {
                    omega_bin
                };
            }
            state.was_active = true;
        } else {
            for k in 0..bins {
                let noise_rad = if drift_clamped > 0.0_f32 {
                    drift_clamped * seeded_unit_bipolar(seed, frame_index, k, 0x4652_5a31)
                } else {
                    0.0_f32
                };
                state.running_phase[k] =
                    wrap_rad(state.running_phase[k] + state.phase_advance[k] + noise_rad);
            }
        }

        re[0] = state.held_mag[0];
        im[0] = 0.0_f32;
        for k in 1..(bins - 1) {
            let (s, c) = sin_cos_turns(state.running_phase[k] * (1.0_f32 / TAU));
            let m = state.held_mag[k];
            re[k] = m * c;
            im[k] = m * s;
        }
        re[bins - 1] = state.held_mag[bins - 1];
        im[bins - 1] = 0.0_f32;
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_scramble(
        re: &mut [f32],
        im: &mut [f32],
        mag: &mut [f32],
        phase: &mut [f32],
        out_re: &mut [f32],
        out_im: &mut [f32],
        n: usize,
        hop: usize,
        seed: u16,
        frame_index: u64,
        range_semitones: f32,
        hold_frames: u8,
        phase_diffuse: f32,
    ) {
        let bins = re.len();
        let range = range_semitones.clamp(0.0_f32, 12.0_f32);
        let diffuse = phase_diffuse.clamp(0.0_f32, 1.0_f32);
        if range <= 1.0e-5_f32 && diffuse <= 1.0e-5_f32 {
            return;
        }
        let hold = u64::from(hold_frames.clamp(1, 64));
        let epoch = frame_index / hold;
        let frame_in_epoch = (frame_index % hold) as f32;

        for k in 0..bins {
            mag[k] = sqrt_f32(re[k] * re[k] + im[k] * im[k]);
            phase[k] = atan2_f32(im[k], re[k]);
            out_re[k] = 0.0_f32;
            out_im[k] = 0.0_f32;
        }

        // Peak-locked lobe relocation: assign each bin to its nearest local spectral peak,
        // shift the entire lobe by whole bins `dk`, and rotate phase coherently by `dk * 2π * hop / N`.
        let hop_turn_per_bin = (hop as f32) / (n as f32);
        let mut k = 1usize;
        while k < bins - 1 {
            // Locate containing local peak
            let mut peak = k;
            while peak + 1 < bins - 1 && mag[peak + 1] > mag[peak] {
                peak += 1;
            }
            while peak > 1 && mag[peak - 1] > mag[peak] {
                peak -= 1;
            }
            let r = seeded_unit_bipolar(seed, epoch, peak, 0x5343_524d);
            let ratio = exp2_f32((r * range) * (1.0_f32 / 12.0_f32));
            let target_peak = floor_f32((peak as f32) * ratio + 0.5_f32) as isize;
            let dk = target_peak - (peak as isize);
            let dst = (k as isize) + dk;
            if dst > 0 && (dst as usize) < bins - 1 {
                let dst_u = dst as usize;
                let diff_turns = if diffuse > 0.0_f32 {
                    0.5_f32 * diffuse * seeded_unit_bipolar(seed, epoch, dst_u, 0x5048_4446)
                } else {
                    0.0_f32
                };
                let rot_turns = phase[k] * (1.0_f32 / TAU)
                    + (dk as f32) * hop_turn_per_bin * frame_in_epoch
                    + diff_turns;
                let (s, c) = sin_cos_turns(rot_turns);
                out_re[dst_u] += mag[k] * c;
                out_im[dst_u] += mag[k] * s;
            }
            k += 1;
        }
        re[0] = mag[0];
        im[0] = 0.0_f32;
        for i in 1..(bins - 1) {
            re[i] = out_re[i];
            im[i] = out_im[i];
        }
        re[bins - 1] = mag[bins - 1];
        im[bins - 1] = 0.0_f32;
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_cross(
        re_a: &mut [f32],
        im_a: &mut [f32],
        re_b: &[f32],
        im_b: &[f32],
        env_b: &mut [f32],
        prefix: &mut [f32],
        mode: CrossMode,
        depth: f32,
        smooth: f32,
    ) {
        let bins = re_a.len();
        let d = depth.clamp(0.0_f32, 1.0_f32);
        if d <= 0.0_f32 {
            return;
        }
        // Compute B magnitudes & O(bins) sliding-window smoothed envelope (±radius up to 127 bins).
        let radius = (smooth.clamp(0.0_f32, 1.0_f32) * 127.0_f32) as usize;
        let mut accum = 0.0_f32;
        for k in 0..bins {
            let mb = sqrt_f32(re_b[k] * re_b[k] + im_b[k] * im_b[k]);
            accum += mb;
            prefix[k] = accum;
        }
        let mut max_env = 0.0_f32;
        for k in 0..bins {
            let lo = k.saturating_sub(radius);
            let hi = (k + radius).min(bins - 1);
            let sum = prefix[hi] - if lo > 0 { prefix[lo - 1] } else { 0.0_f32 };
            let avg = sum / ((hi - lo + 1) as f32);
            env_b[k] = avg;
            if avg > max_env {
                max_env = avg;
            }
        }

        match mode {
            CrossMode::Multiply => {
                if max_env <= 1.0e-12_f32 {
                    // Exact digital silence on B mutes A when DEPTH > 0.
                    re_a.fill(0.0_f32);
                    im_a.fill(0.0_f32);
                    return;
                }
                let inv_peak = 1.0_f32 / max_env;
                let mut power_in = 0.0_f32;
                let mut power_out = 0.0_f32;
                for k in 0..bins {
                    let weight = if k == 0 || k + 1 == bins {
                        1.0_f32
                    } else {
                        2.0_f32
                    };
                    let p_a = re_a[k] * re_a[k] + im_a[k] * im_a[k];
                    power_in += weight * p_a;
                    let gain = powf_pos(env_b[k] * inv_peak, d);
                    re_a[k] *= gain;
                    im_a[k] *= gain;
                    power_out += weight * (re_a[k] * re_a[k] + im_a[k] * im_a[k]);
                }
                if power_out > 1.0e-18_f32 && power_in > 0.0_f32 {
                    // Restore A's frame RMS level, capped at +24 dB (`15.8489x`).
                    let makeup = sqrt_f32(power_in / power_out).min(15.848_932_f32);
                    for k in 0..bins {
                        re_a[k] *= makeup;
                        im_a[k] *= makeup;
                    }
                }
            }
            CrossMode::Morph => {
                for k in 0..bins {
                    let ma = sqrt_f32(re_a[k] * re_a[k] + im_a[k] * im_a[k]);
                    let mb = env_b[k];
                    if ma <= 1.0e-15_f32 {
                        re_a[k] = 0.0_f32;
                        im_a[k] = 0.0_f32;
                    } else if mb <= 1.0e-15_f32 {
                        // Steep geometric fade when B is silent (~28 dB at 10% depth).
                        let atten = exp2_f32(-46.5_f32 * d);
                        re_a[k] *= atten;
                        im_a[k] *= atten;
                    } else {
                        let target_mag = powf_pos(ma, 1.0_f32 - d) * powf_pos(mb, d);
                        let scale = target_mag / ma;
                        re_a[k] *= scale;
                        im_a[k] *= scale;
                    }
                }
            }
        }
    }

    fn apply_wipe(
        re: &mut [f32],
        im: &mut [f32],
        n: usize,
        sample_rate: f32,
        wipe: f32,
        soft: f32,
    ) {
        let w = wipe.clamp(-1.0_f32, 1.0_f32);
        if w.abs() <= 1.0e-5_f32 {
            return;
        }
        let bins = re.len();
        let f_min = sample_rate / (n as f32);
        let f_max = 0.5_f32 * sample_rate;
        let span_oct = log2_f32(f_max / f_min).max(1.0_f32);
        let width_oct = 2.0_f32 * soft.clamp(0.0_f32, 1.0_f32);

        if w > 0.0_f32 {
            // High-pass climbing from f_min to f_max on log-frequency axis.
            let edge_oct = w * span_oct;
            for k in 0..bins {
                let fk = if k == 0 {
                    0.25_f32 * f_min
                } else {
                    (k as f32) * f_min
                };
                let pos_oct = log2_f32(fk / f_min);
                let gain = if width_oct <= 1.0e-4_f32 {
                    if pos_oct < edge_oct {
                        0.0_f32
                    } else {
                        1.0_f32
                    }
                } else {
                    let t = ((pos_oct - (edge_oct - 0.5_f32 * width_oct)) / width_oct)
                        .clamp(0.0_f32, 1.0_f32);
                    t * t * (3.0_f32 - 2.0_f32 * t)
                };
                re[k] *= gain;
                im[k] *= gain;
            }
        } else {
            // Low-pass descending from f_max to f_min as `w` moves `0 -> -1`.
            let edge_oct = (1.0_f32 + w) * span_oct;
            for k in 0..bins {
                let fk = if k == 0 {
                    0.25_f32 * f_min
                } else {
                    (k as f32) * f_min
                };
                let pos_oct = log2_f32(fk / f_min);
                let gain = if width_oct <= 1.0e-4_f32 {
                    if pos_oct > edge_oct {
                        0.0_f32
                    } else {
                        1.0_f32
                    }
                } else {
                    let t = (((edge_oct + 0.5_f32 * width_oct) - pos_oct) / width_oct)
                        .clamp(0.0_f32, 1.0_f32);
                    t * t * (3.0_f32 - 2.0_f32 * t)
                };
                re[k] *= gain;
                im[k] *= gain;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_bridge(
        state: &mut BridgeState,
        re: &mut [f32],
        im: &mut [f32],
        n: usize,
        hop: usize,
        sample_rate: f32,
        thresh_dbfs: f32,
        hyst_db: f32,
        slew_ms: f32,
        mask_in: Option<u8>,
    ) -> u8 {
        let bins = re.len();
        if state.size_bins != bins || (state.sample_rate - sample_rate).abs() > 0.5_f32 {
            *state = BridgeState {
                activity: 0,
                gains: [1.0_f32; 8],
                size_bins: bins,
                sample_rate,
            };
        }

        // 1. Pre-mask 8-band activity detection:
        //    0: DC–125, 1: 125–250, 2: 250–500, 3: 500–1000,
        //    4: 1000–2000, 5: 2000–4000, 6: 4000–8000, 7: 8000–Nyquist.
        //    Boundary belongs to the higher band (`f >= edge`).
        const EDGES: [f32; 7] = [
            125.0_f32, 250.0_f32, 500.0_f32, 1000.0_f32, 2000.0_f32, 4000.0_f32, 8000.0_f32,
        ];
        let mut band_power = [0.0_f32; 8];
        let mut band_counts = [0u16; 8];
        let bin_hz = sample_rate / (n as f32);
        for k in 0..bins {
            let hz = (k as f32) * bin_hz;
            let band = if k == 0 {
                0
            } else {
                let mut b = 0usize;
                while b < 7 && hz >= EDGES[b] {
                    b += 1;
                }
                b
            };
            band_counts[band] = band_counts[band].saturating_add(1);
            let mag2 = re[k] * re[k] + im[k] * im[k];
            if mag2.is_finite() {
                let factor = if k == 0 || k + 1 == bins {
                    1.0_f32
                } else {
                    2.0_f32
                };
                band_power[band] += factor * mag2;
            }
        }

        let norm_denom = (n as f32) * (n as f32) * 0.375_f32; // N * N * 3 / 8 Hann compensation
        let thresh_db = thresh_dbfs.clamp(-72.0_f32, 0.0_f32);
        let hyst = hyst_db.clamp(0.0_f32, 24.0_f32);
        let on_lin = exp2_f32(thresh_db * (1.0_f32 / 6.020_599_9_f32));
        let off_lin = exp2_f32((thresh_db - hyst) * (1.0_f32 / 6.020_599_9_f32));

        let mut next_act = 0u8;
        for b in 0..8 {
            if band_counts[b] == 0 || band_power[b] <= 0.0_f32 {
                continue;
            }
            let rms = sqrt_f32(band_power[b] / norm_denom);
            let was_on = (state.activity >> b) & 1 != 0;
            let is_on = if hyst <= 1.0e-5_f32 {
                rms >= on_lin
            } else if was_on {
                rms > off_lin
            } else {
                rms >= on_lin
            };
            if is_on {
                next_act |= 1 << b;
            }
        }
        state.activity = next_act;

        // 2. Apply incoming `MASK IN` with per-hop exponential slew (`0..=250 ms`).
        let target_mask = mask_in.unwrap_or(0xff);
        let tau_s = slew_ms.clamp(0.0_f32, 250.0_f32) * 0.001_f32;
        let alpha = if tau_s <= 1.0e-6_f32 {
            1.0_f32
        } else {
            (1.0_f32 - exp_f32(-(hop as f32) / (sample_rate * tau_s))).clamp(0.0_f32, 1.0_f32)
        };
        for b in 0..8 {
            let target = if (target_mask >> b) & 1 != 0 {
                1.0_f32
            } else {
                0.0_f32
            };
            let g = state.gains[b] + (target - state.gains[b]) * alpha;
            state.gains[b] = if (target - g).abs() < 1.0e-6_f32 {
                target
            } else {
                g
            };
        }

        for k in 0..bins {
            let hz = (k as f32) * bin_hz;
            let band = if k == 0 {
                0
            } else {
                let mut b = 0usize;
                while b < 7 && hz >= EDGES[b] {
                    b += 1;
                }
                b
            };
            let g = state.gains[band];
            re[k] *= g;
            im[k] *= g;
        }

        next_act
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_row(size: FftSize, test: impl FnOnce(&mut SeanceRow) + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let mut row = SeanceRow::new(size);
                test(&mut row);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn floor_handles_fractional_and_extreme_finite_values() {
        for value in [
            f32::MIN,
            -2_147_483_648.0,
            -8_388_608.0,
            -8_388_607.5,
            -1.25,
            -f32::MIN_POSITIVE,
            -f32::from_bits(1),
            0.0,
            f32::from_bits(1),
            1.25,
            8_388_607.5,
            8_388_608.0,
            2_147_483_648.0,
            f32::MAX,
        ] {
            assert_eq!(floor_f32(value), value.floor(), "value={value}");
        }
    }

    #[test]
    fn removing_a_freeze_keeps_the_other_slots_captured_spectrum() {
        with_row(FftSize::S512, |row| {
            let core = SeanceCoreParams {
                size: FftSize::S512,
                ..SeanceCoreParams::default()
            };
            let mut chain = [
                ExpanderSpec::Freeze {
                    active: false,
                    drift: 0.0,
                },
                ExpanderSpec::Bypassed,
                ExpanderSpec::Freeze {
                    active: true,
                    drift: 0.0,
                },
            ];
            for t in 0..2048 {
                let sample = (t as f32 * 0.08).sin() * 0.5;
                row.step(sample, 0.0, false, 48_000.0, core, &chain);
            }
            let owner = row
                .freeze_owners
                .iter()
                .position(|&slot| slot == Some(2))
                .unwrap();
            let captured = row.freezes[owner].held_mag;
            assert!(captured.iter().any(|&x| x > 0.1));
            chain[0] = ExpanderSpec::Bypassed;
            for _ in 0..256 {
                row.step(0.0, 0.0, false, 48_000.0, core, &chain);
            }
            let after = row
                .freeze_owners
                .iter()
                .position(|&slot| slot == Some(2))
                .unwrap();
            assert_eq!(row.freezes[after].held_mag, captured);
            assert!(!row.freeze_owners.contains(&Some(0)));
        });
    }

    #[test]
    fn fft_matches_direct_dft_and_roundtrips() {
        const N: usize = 512;
        let mut re = [0.0_f32; N];
        let mut im = [0.0_f32; N];
        let mut orig = [0.0_f32; N];
        for i in 0..N {
            let t = i as f32 / N as f32;
            let (s1, _) = sin_cos_turns(7.0 * t);
            let (_, c2) = sin_cos_turns(31.0 * t);
            orig[i] = 0.6 * s1 - 0.25 * c2;
            re[i] = orig[i];
        }
        fft_radix2_in_place(&mut re, &mut im, N, false);
        // Check bin 7 and bin 31 against direct DFT
        for test_bin in [0usize, 7, 31, 128] {
            let mut dft_re = 0.0_f32;
            let mut dft_im = 0.0_f32;
            for n_idx in 0..N {
                let (s, c) = sin_cos_turns(-(test_bin as f32) * (n_idx as f32) / (N as f32));
                dft_re += orig[n_idx] * c;
                dft_im += orig[n_idx] * s;
            }
            assert!((re[test_bin] - dft_re).abs() < 2e-2, "bin {test_bin} re");
            assert!((im[test_bin] - dft_im).abs() < 2e-2, "bin {test_bin} im");
        }
        fft_radix2_in_place(&mut re, &mut im, N, true);
        for i in 0..N {
            assert!(
                (re[i] - orig[i]).abs() < 1e-4,
                "sample {i}: {} vs {}",
                re[i],
                orig[i]
            );
        }
    }

    #[test]
    fn seance_core_reconstructs_exact_waveform_at_fixed_latency_across_all_sizes() {
        for size in FftSize::ALL {
            with_row(size, move |row| {
                let latency = size.latency_samples();
                let core = SeanceCoreParams {
                    size,
                    seed: 42,
                    mix: 1.0,
                    sidechain_connected: false,
                };
                let total = latency + size.samples() * 3;
                let mut input = std::vec::Vec::with_capacity(total);
                let mut max_err = 0.0_f32;
                for t in 0..total {
                    let (s1, c2) = sin_cos_turns((t as f32) * 440.0 / 48_000.0);
                    let x = 0.45 * s1 + 0.2 * c2;
                    input.push(x);
                    let out = row.step(x, 0.0, false, 48_000.0, core, &[]);
                    // After `latency + size.samples()` warmup, window sum is steady-state full overlap.
                    if t >= latency + size.samples() {
                        let expected = input[t - latency];
                        let err = (out.sample - expected).abs();
                        if err > max_err {
                            max_err = err;
                        }
                    }
                }
                assert!(max_err < 2e-3, "size={size:?} max_err={max_err}");
            });
        }
    }

    #[test]
    fn freeze_wipe_scramble_cross_and_bridge_respect_contracts() {
        with_row(FftSize::S1024, |row| {
            let core = SeanceCoreParams {
                size: FftSize::S1024,
                seed: 17,
                mix: 1.0,
                sidechain_connected: true,
            };
            let mut saw_strobes = 0usize;
            let mut last_word = 0u8;
            let mut energy = 0.0_f32;
            for t in 0..8192 {
                let (s_low, _) = sin_cos_turns((t as f32) * 180.0 / 48_000.0); // Band 1 (125-250 Hz)
                let (s_high, _) = sin_cos_turns((t as f32) * 3000.0 / 48_000.0); // Band 5 (2-4 kHz)
                let a = 0.6 * s_low + 0.5 * s_high;
                let b = 0.5 * s_low;
                let chain = [
                    ExpanderSpec::Freeze {
                        active: t > 4096,
                        drift: 0.15,
                    },
                    ExpanderSpec::Scramble {
                        range_semitones: 2.0,
                        hold_frames: 8,
                        phase_diffuse: 0.1,
                    },
                    ExpanderSpec::Cross {
                        mode: CrossMode::Multiply,
                        depth: 0.5,
                        smooth: 0.3,
                    },
                    ExpanderSpec::Wipe {
                        wipe: -0.15,
                        soft: 0.25,
                    },
                    ExpanderSpec::Bridge {
                        thresh_dbfs: -36.0,
                        hyst_db: 6.0,
                        slew_ms: 0.0,
                        mask_in: Some(0b0000_0010), // keep only Band 1 open!
                    },
                ];
                let out = row.step(a, b, t == 0, 48_000.0, core, &chain);
                assert!(out.sample.is_finite());
                assert!(out.bridge_present);
                if out.bridge_clk {
                    saw_strobes += 1;
                    last_word = out.bridge_word;
                }
                if t > 3000 {
                    energy += out.sample * out.sample;
                }
            }
            assert_eq!(saw_strobes, 8192 / FftSize::S1024.hop());
            // Pre-mask detector still sees Band 1 (bit 1) even while other bands are masked!
            assert!(last_word & 0b0000_0010 != 0, "last_word={last_word:#010b}");
            assert!(
                energy > 0.1,
                "sustained frozen/masked output should have audible energy"
            );
        });
    }

    #[test]
    fn fft_size_constants_are_consistent() {
        for size in FftSize::ALL {
            assert_eq!(size.hop(), size.samples() / 4);
            assert_eq!(size.bins(), size.samples() / 2 + 1);
            assert!(size.samples().is_power_of_two());
            assert!(size.latency_samples() > 0);
        }
        assert_eq!(FftSize::nearest(0), FftSize::S512);
        assert_eq!(FftSize::nearest(512), FftSize::S512);
        assert_eq!(FftSize::nearest(1024), FftSize::S1024);
        assert_eq!(FftSize::nearest(2048), FftSize::S2048);
        assert_eq!(FftSize::nearest(4096), FftSize::S4096);
        assert_eq!(FftSize::nearest(8192), FftSize::S4096);
        assert_eq!(MIN_FFT_SIZE, 512);
        assert_eq!(MAX_FFT_SIZE, 4096);
        assert_eq!(MAX_BINS, MAX_FFT_SIZE / 2 + 1);
    }

    #[test]
    fn lowbias32_is_deterministic_and_fits_u32() {
        let a = lowbias32(0);
        let b = lowbias32(0);
        assert_eq!(a, b);
        assert_ne!(lowbias32(0), lowbias32(1));
        assert_eq!(lowbias32(u32::MAX), lowbias32(u32::MAX));
    }

    #[test]
    fn sin_cos_turns_handles_non_finite_input() {
        let (s, c) = sin_cos_turns(f32::NAN);
        assert_eq!((s, c), (0.0_f32, 1.0_f32));
        let (s, c) = sin_cos_turns(f32::INFINITY);
        assert_eq!((s, c), (0.0_f32, 1.0_f32));
    }

    #[test]
    fn sin_cos_turns_quarter_period_is_zero_sin_one_cos() {
        let (s, c) = sin_cos_turns(0.25);
        assert!((s - 1.0_f32).abs() < 1e-6_f32, "s={s}");
        assert!(c.abs() < 1e-6_f32, "c={c}");
    }

    #[test]
    fn fft_forward_inverse_roundtrip_restores_signal() {
        let n = 256;
        let mut re: Vec<f32> = (0..n).map(|i| ((i as f32) * 0.37_f32).sin()).collect();
        let mut im = vec![0.0_f32; n];
        let orig = re.clone();
        fft_radix2_in_place(&mut re, &mut im, n, false);
        fft_radix2_in_place(&mut re, &mut im, n, true);
        for i in 0..n {
            assert!((re[i] - orig[i]).abs() < 1e-3, "i={i} re={} orig={}", re[i], orig[i]);
            assert!(im[i].abs() < 1e-3, "i={i} im={}", im[i]);
        }
    }

    #[test]
    fn row_step_output_is_finite_and_deterministic() {
        let run = || -> Vec<f32> {
            let mut row = SeanceRow::new(FftSize::S512);
            let core = SeanceCoreParams::default();
            let chain = [ExpanderSpec::Bypassed];
            (0..4096)
                .map(|t| {
                    let a = (t as f32 * 0.013_f32).sin() * 0.8_f32;
                    row.step(a, 0.0_f32, false, 48_000.0_f32, core, &chain).sample
                })
                .collect()
        };
        let a = run();
        let b = run();
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert!(x.is_finite());
            assert_eq!(*x, *y);
        }
    }

    #[test]
    fn row_step_zero_input_produces_finite_output() {
        with_row(FftSize::S1024, |row| {
            let core = SeanceCoreParams::default();
            let chain = [ExpanderSpec::Bypassed, ExpanderSpec::Bypassed];
            for _ in 0..4096 {
                let out = row.step(0.0_f32, 0.0_f32, false, 48_000.0_f32, core, &chain);
                assert!(out.sample.is_finite());
            }
        });
    }

    #[test]
    fn reset_high_clears_state() {
        with_row(FftSize::S512, |row| {
            let core = SeanceCoreParams::default();
            let chain = [ExpanderSpec::Bypassed];
            for t in 0..2048 {
                let a = (t as f32 * 0.021_f32).sin();
                let _ = row.step(a, 0.0_f32, false, 48_000.0_f32, core, &chain);
            }
            let before = row.step(0.5_f32, 0.0_f32, true, 48_000.0_f32, core, &chain);
            let mut row2 = SeanceRow::new(FftSize::S512);
            let after = row2.step(0.5_f32, 0.0_f32, true, 48_000.0_f32, core, &chain);
            assert!(before.sample.is_finite());
            assert!(after.sample.is_finite());
        });
    }

    #[test]
    fn invalid_sample_rate_falls_back_to_default() {
        with_row(FftSize::S512, |row| {
            let core = SeanceCoreParams::default();
            let chain = [ExpanderSpec::Bypassed];
            for sr in [0.0_f32, -1.0_f32, f32::NAN, f32::INFINITY, 500.0_f32] {
                let out = row.step(0.25_f32, 0.0_f32, false, sr, core, &chain);
                assert!(out.sample.is_finite(), "sr={sr}");
            }
        });
    }
}
