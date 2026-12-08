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
//! Spectral work is sliced across the existing 64-sample row deadline. Both dry
//! and wet audio retain exactly `N - 1 + 64` samples of delay. Bridge publishes
//! at the fixed deadline, 64 samples after analysis begins, on both stereo rows.

use core::f32::consts::{PI, TAU};

use crate::spectral_canvas::SpectralCanvasImage;

#[path = "seance_math.rs"]
mod math;
#[path = "seance_scheduler.rs"]
mod scheduler;
use scheduler::SpectralJob;

pub const MIN_FFT_SIZE: usize = 512;
pub const MAX_FFT_SIZE: usize = 4096;
pub const MAX_BINS: usize = MAX_FFT_SIZE / 2 + 1;
/// Processing deadline and fixed publication offset from each analysis hop.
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
pub(crate) const fn floor_f32(x: f32) -> f32 {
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
    math::portable_sqrt_f32(x)
}

/// High-accuracy `no_std` sine/cosine on unit turns (`1.0` = `2π`), accurate to `< 2e-7`
/// so 4096-point overlap-add FFT reconstruction exceeds 96 dB SNR.
#[inline]
pub(crate) const fn sin_cos_turns(turns: f32) -> (f32, f32) {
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
    /// Scale (multiply) or replace the live spectral frame with a beat-tied
    /// painted image. `beat` is transport time and is filled in at runtime;
    /// the image itself arrives as a borrowed `SpectralCanvasImage`.
    Canvas {
        active: bool,
        replace: bool,
        beat: f32,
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
    waiting_for_signal: bool,
    held_mix: f32,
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
            waiting_for_signal: false,
            held_mix: 0.0,
        }
    }
}

impl FreezeState {
    fn invalidate(&mut self) {
        self.was_active = false;
        self.size_bins = 0;
        self.has_prev_live = false;
        self.waiting_for_signal = false;
        self.held_mix = 0.0;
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
    /// `true` for exactly one engine sample at the hop's fixed 64-sample deadline.
    /// This describes the processed spectral frame, not the later audible input.
    pub bridge_clk: bool,
    pub bridge_present: bool,
}

#[derive(Clone, Default)]
struct FreezeGate {
    connected: bool,
    high: bool,
    capture_pending: bool,
    drift: f32,
    release_ms: f32,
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
    job: SpectralJob,
    bridge_deadline_left: usize,
    next_bridge_word: u8,
    next_bridge_present: bool,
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
    scratch_peak: [u16; MAX_BINS],
    expanders: [ExpanderRuntime; MAX_ROW_EXPANDERS],
    freezes: [FreezeState; MAX_FREEZE_SLOTS],
    freeze_gate: FreezeGate,
    samples_since_signal: usize,
    freeze_owners: [Option<usize>; MAX_FREEZE_SLOTS],
    last_bridge_word: u8,
    pending_bridge_strobe: bool,
    prev_reset_high: bool,
}

impl Default for SeanceRow {
    fn default() -> Self {
        let mut row = core::mem::MaybeUninit::uninit();
        Self::init(&mut row);
        // SAFETY: init has initialized the entire row.
        unsafe { row.assume_init() }
    }
}

impl SeanceRow {
    /// Build a default row directly in caller-owned storage.
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        let row = init_fields!(slot, Self {
            size: FftSize::S2048,
            hop_counter: 0,
            frame_index: 0,
            in_ring_a => |slot| crate::init::copy(slot, &[0.0_f32; MAX_FFT_SIZE]),
            in_ring_b => |slot| crate::init::copy(slot, &[0.0_f32; MAX_FFT_SIZE]),
            in_write: 0,
            ola_sum => |slot| crate::init::copy(slot, &[0.0_f32; MAX_FFT_SIZE * 2]),
            ola_wsum => |slot| crate::init::copy(slot, &[0.0_f32; MAX_FFT_SIZE * 2]),
            ola_cursor: 0,
            job: SpectralJob::default(),
            bridge_deadline_left: 0,
            next_bridge_word: 0,
            next_bridge_present: false,
            dry_ring => |slot| crate::init::copy(slot, &[0.0_f32; DRY_RING_LEN]),
            dry_write: 0,
            window => |slot| crate::init::copy(slot, &[0.0_f32; MAX_FFT_SIZE]),
            fft_re_a => |slot| crate::init::copy(slot, &[0.0_f32; MAX_FFT_SIZE]),
            fft_im_a => |slot| crate::init::copy(slot, &[0.0_f32; MAX_FFT_SIZE]),
            fft_re_b => |slot| crate::init::copy(slot, &[0.0_f32; MAX_FFT_SIZE]),
            fft_im_b => |slot| crate::init::copy(slot, &[0.0_f32; MAX_FFT_SIZE]),
            scratch_mag => |slot| crate::init::copy(slot, &[0.0_f32; MAX_BINS]),
            scratch_phase => |slot| crate::init::copy(slot, &[0.0_f32; MAX_BINS]),
            scratch_out_re => |slot| crate::init::copy(slot, &[0.0_f32; MAX_BINS]),
            scratch_out_im => |slot| crate::init::copy(slot, &[0.0_f32; MAX_BINS]),
            scratch_peak => |slot| crate::init::copy(slot, &[0; MAX_BINS]),
            expanders: [ExpanderRuntime::default(); MAX_ROW_EXPANDERS],
            freezes => |slot| crate::init::array(slot, |_| FreezeState::default()),
            freeze_gate: FreezeGate::default(),
            samples_since_signal: 0,
            freeze_owners: [None; MAX_FREEZE_SLOTS],
            last_bridge_word: 0,
            pending_bridge_strobe: false,
            prev_reset_high: false,
        });
        row.rebuild_window();
        row
    }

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
            self.job = SpectralJob::default();
            self.bridge_deadline_left = 0;
            self.next_bridge_word = 0;
            self.next_bridge_present = false;
            self.expanders = [ExpanderRuntime::default(); MAX_ROW_EXPANDERS];
            for frz in &mut self.freezes {
                frz.invalidate();
            }
            self.samples_since_signal = 0;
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
        self.job = SpectralJob::default();
        self.bridge_deadline_left = 0;
        self.next_bridge_word = 0;
        self.next_bridge_present = false;
        self.dry_ring.fill(0.0_f32);
        self.dry_write = 0;
        self.expanders = [ExpanderRuntime::default(); MAX_ROW_EXPANDERS];
        for frz in &mut self.freezes {
            frz.invalidate();
        }
        self.freeze_gate = FreezeGate::default();
        self.samples_since_signal = 0;
        self.freeze_owners = [None; MAX_FREEZE_SLOTS];
        self.last_bridge_word = 0;
        self.pending_bridge_strobe = false;
        self.prev_reset_high = false;
    }

    /// Post-expander freeze for a patch node, with a sample-latched rising edge.
    pub(crate) fn set_freeze_gate(
        &mut self, connected: bool, high: bool, drift: f32, release_ms: f32,
    ) {
        let gate = &mut self.freeze_gate;
        gate.capture_pending |= high && !gate.high;
        gate.connected = connected;
        gate.high = high;
        gate.drift = drift;
        gate.release_ms = release_ms;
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
        canvas: Option<SpectralCanvasImage<'_>>,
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
        if self.samples_since_signal > 0 || a.abs() > 1e-7 {
            self.samples_since_signal = (self.samples_since_signal + 1).min(n);
        }

        let mut bridge_present = false;
        self.pending_bridge_strobe = false;
        if self.bridge_deadline_left > 0 {
            self.bridge_deadline_left -= 1;
            if self.bridge_deadline_left == 0 {
                debug_assert!(self.job.is_idle());
                self.last_bridge_word = self.next_bridge_word;
                self.pending_bridge_strobe = self.next_bridge_present;
            }
        }
        for spec in chain.iter().take(MAX_ROW_EXPANDERS) {
            if matches!(spec, ExpanderSpec::Bridge { .. }) {
                bridge_present = true;
            }
        }

        // Start a frame at the same hop boundary as the serial reference. Its
        // work is spread across at most 64 samples, and its OLA destination is
        // fixed at this cursor + 64, regardless of which slice finishes first.
        // This spends the former FIFO delay on processing without changing L.
        if self.hop_counter >= hop {
            self.hop_counter = 0;
            self.begin_spectral_hop(sr, core, chain);
            self.frame_index = self.frame_index.wrapping_add(1);
        }
        self.process_spectral_slice(chain, canvas);

        // Pop the already completed, latency-aligned overlap-add output.
        let sum = self.ola_sum[self.ola_cursor];
        let wsum = self.ola_wsum[self.ola_cursor];
        self.ola_sum[self.ola_cursor] = 0.0_f32;
        self.ola_wsum[self.ola_cursor] = 0.0_f32;
        self.ola_cursor = (self.ola_cursor + 1) & ola_mask;

        let wet = if wsum > 1.0e-6_f32 {
            flush_denorm(sum / wsum)
        } else {
            0.0_f32
        };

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
                row.step(sample, 0.0, false, 48_000.0, core, &chain, None);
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
                row.step(0.0, 0.0, false, 48_000.0, core, &chain, None);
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
                    let out = row.step(x, 0.0, false, 48_000.0, core, &[], None);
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
                let out = row.step(a, b, t == 0, 48_000.0, core, &chain, None);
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
            assert_eq!(
                saw_strobes,
                (8192 - DEADLINE_SAMPLES) / FftSize::S1024.hop()
            );
            // Pre-mask detector still sees Band 1 (bit 1) even while other bands are masked!
            assert!(last_word & 0b0000_0010 != 0, "last_word={last_word:#010b}");
            assert!(
                energy > 0.1,
                "sustained frozen/masked output should have audible energy"
            );
        });
    }
}

#[cfg(test)]
#[path = "seance_tests.rs"]
mod scheduling_tests;
