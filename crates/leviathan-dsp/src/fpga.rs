// SPDX-License-Identifier: BSD-3-Clause
// Clean-room gate/LUT-level FPGA die & NCO oscillator prototype for `leviathan-dsp`.
// Notice: Hardware parity has not been established.

use core::mem::MaybeUninit;

// ============================================================================
// Wire Map on the 64-Bit Die Interconnect Bus (`u64`)
// ============================================================================
// Wires 0..16  : Primary 32-bit Hard NCO (`nco_a`) bits [16..31] (15 = MSB)
// Wires 16..24 : Secondary 32-bit Hard NCO (`nco_b`) bits [24..31] (23 = MSB)
// Wire  24     : CONST_0 (hard ground)
// Wire  25     : CONST_1 (hard Vcc)
// Wire  26     : NCO_A_CARRY (1-tick terminal count pulse on primary wrap)
// Wire  27     : PWM_CMP (`nco_a[31:16] < pwm_threshold`)
// Wire  28     : LFSR_OUT (16-bit maximal-length Galois LFSR LSB)
// Wire  29     : BRAM_MSB (MSB of 64x8 hard Block RAM read latch)
// Wire  30     : PDM_FB (1-bit Sigma-Delta DAC quantizer feedback bit)
// Wire  31     : RING_NODE (unclocked 3-inverter metastable ring tap)
// Wires 32..64 : CLB[0..31] configurable logic block outputs
// ============================================================================

pub const NUM_CLBS: usize = 32;
pub const BRAM_BYTES: usize = 64;

pub const WIRE_NCO_A_BASE: u8 = 0;
pub const WIRE_NCO_A_MSB: u8 = 15;
pub const WIRE_NCO_B_BASE: u8 = 16;
pub const WIRE_NCO_B_MSB: u8 = 23;
pub const WIRE_CONST_0: u8 = 24;
pub const WIRE_CONST_1: u8 = 25;
pub const WIRE_NCO_A_CARRY: u8 = 26;
pub const WIRE_PWM_CMP: u8 = 27;
pub const WIRE_LFSR_OUT: u8 = 28;
pub const WIRE_BRAM_MSB: u8 = 29;
pub const WIRE_PDM_FB: u8 = 30;
pub const WIRE_RING_NODE: u8 = 31;
pub const WIRE_CLB_BASE: u8 = 32;

/// CLB architectural mode flags.
pub const CLB_USE_DFF: u8 = 1 << 0;
pub const CLB_CARRY_EN: u8 = 1 << 1;
pub const CLB_DFF_CE_I3: u8 = 1 << 2;
pub const CLB_SYNC_RESET: u8 = 1 << 3;

/// Common 4-input LUT truth tables (`idx = i0 | (i1<<1) | (i2<<2) | (i3<<3)`).
pub const LUT4_ZERO: u16 = 0x0000;
pub const LUT4_I0: u16 = 0xAAAA;
pub const LUT4_NOT_I0: u16 = 0x5555;
pub const LUT4_XOR2: u16 = 0x6666; // I0 ^ I1
pub const LUT4_XNOR2: u16 = 0x9999; // ~(I0 ^ I1)
pub const LUT4_XOR3: u16 = 0x9696; // I0 ^ I1 ^ I2
pub const LUT4_AND2: u16 = 0x8888; // I0 & I1
pub const LUT4_MUX2: u16 = 0xCACA; // I2 ? I1 : I0
pub const LUT4_MAJ3: u16 = 0xE8E8; // Majority(I0, I1, I2)

/// Output I/O pad Digital-to-Analog conversion topology.
#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DacMode {
    /// 2nd-order error-feedback 1-bit pulse-density Sigma-Delta DAC at chip clock.
    SigmaDelta1Bit = 0,
    /// Discrete 8-pad R-2R resistor ladder with optional MSB mismatch & carry glitch.
    R2rLadder8Bit = 1,
}

/// Configuration for a single 4-input LUT + Carry + D-Flip-Flop slice (8 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ClbConfig {
    /// 16-bit truth table indexed by `(i0) | (i1 << 1) | (i2 << 2) | (i3 << 3)`.
    pub lut4: u16,
    /// Four 6-bit wire indices (`0..63`) selecting sources from the 64-wire bus.
    pub inputs: [u8; 4],
    /// Bitmask of `CLB_*` flags (`USE_DFF`, `CARRY_EN`, `DFF_CE_I3`, `SYNC_RESET`).
    pub flags: u8,
    /// Critical-path gate-delay weight (`0..15`) for starved-carry stress simulation.
    pub skew_cost: u8,
}

impl ClbConfig {
    pub const PASSTHROUGH_ZERO: Self = Self {
        lut4: LUT4_ZERO,
        inputs: [WIRE_CONST_0; 4],
        flags: 0,
        skew_cost: 0,
    };
}

/// Complete chip bitstream (CLB array + BRAM address mux + output I/O pad map).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct FpgaBitstream {
    pub clbs: [ClbConfig; NUM_CLBS],
    /// Six wire selectors (`0..63`) forming the 6-bit BRAM read address (`0..63`).
    pub bram_addr_wires: [u8; 6],
    /// Eight wire selectors (`0..63`) driving the 8-bit output DAC pad bank (`[0]`=LSB, `[7]`=MSB).
    pub out_pads: [u8; 8],
    /// If true, wire-ORs the 8-bit BRAM read byte XORed onto the DAC pad word.
    pub mix_bram_to_pads: bool,
    pub dac_mode: DacMode,
}

/// Stack-safe, `no_std`, zero-allocation whole-chip FPGA oscillator (`< 640` bytes).
#[repr(C)]
#[derive(Clone, Debug)]
pub struct FpgaChipOsc {
    // Active programmable logic configuration & 64x8 SRAM tile
    pub bitstream: FpgaBitstream,
    pub bram: [u8; BRAM_BYTES],

    // Die state buses (1 bit per wire/cell)
    pub bus: u64,
    pub dff_reg: u64,
    comb_prev: u64,

    // Hard silicon peripherals (dual 32-bit NCOs, Galois LFSR, ring state)
    nco_a: u32,
    nco_b: u32,
    inc_a: u32,
    inc_b: u32,
    lfsr: u16,
    bram_latch: u8,
    prev_dac_code: u8,
    pdm_fb_bit: u8,
    ring_state: u8,

    // User / CV macro parameters
    sample_rate: f32,
    inv_sample_rate: f32,
    oversample: u8,
    freq_hz: f32,
    detune_ratio: f32,
    pwm_thresh: u16,
    /// Core undervoltage / timing-stress (`0.0..1.0`): truncates ripple carry & triggers metastability.
    die_stress: f32,
    /// R-2R MSB resistor ladder trim mismatch (`-0.25..0.25`).
    r2r_mismatch: f32,
    hard_sync_b: bool,
    /// Optional 16-bit LUT morph mask XORed onto active CLBs for live tracker modulation.
    lut_xor_mask: u16,

    // 2nd-order Sigma-Delta DAC error-feedback integrators (fixed-point Q16)
    sd_err1: i32,
    sd_err2: i32,

    // TPT 2-pole SVF analog reconstruction filter + DC blocker
    svf_ic1eq: f32,
    svf_ic2eq: f32,
    svf_g: f32,
    svf_k: f32,
    dc_x1: f32,
    dc_y1: f32,
}

#[inline(always)]
fn f32_abs(x: f32) -> f32 {
    f32::from_bits(x.to_bits() & 0x7FFF_FFFF)
}

#[inline(always)]
fn flush_subnormal(x: f32) -> f32 {
    if f32_abs(x) < 1e-20_f32 {
        0.0_f32
    } else {
        x
    }
}

/// Pure polynomial `tan(pi * fc / fs)` approximation (`no_std`, zero `libm`).
/// Accurate across `0.0 < fc / fs <= 0.42`.
#[inline(always)]
fn fast_tan_pi(norm_freq: f32) -> f32 {
    let f = norm_freq.clamp(0.0005_f32, 0.42_f32);
    let x = 3.141_592_7_f32 * f;
    let x2 = x * x;
    // Pade [3/2] rational approximation of tan(x)
    let num = x * (15.0_f32 - x2);
    let den = 15.0_f32 - 6.0_f32 * x2;
    num / den.max(0.25_f32)
}

impl FpgaChipOsc {
    /// Initializes an `FpgaChipOsc` directly in place inside `MaybeUninit<Self>`
    /// so large containers (`SynthRack`, `PatchState`) never copy chip state on the stack.
    pub fn init_in_place(slot: &mut MaybeUninit<Self>, sample_rate: f32) {
        let sr = sample_rate.max(8_000.0_f32);
        let oversample = 8_u8;
        let ptr = slot.as_mut_ptr();

        // SAFETY: Every field of `FpgaChipOsc` is explicitly initialized through raw field writes
        // without constructing a temporary `Self` on the stack.
        unsafe {
            core::ptr::addr_of_mut!((*ptr).bitstream).write(preset_super_nco_saw());
            core::ptr::addr_of_mut!((*ptr).bram).write(default_sine_fold_bram());
            core::ptr::addr_of_mut!((*ptr).bus).write(1_u64 << WIRE_CONST_1);
            core::ptr::addr_of_mut!((*ptr).dff_reg).write(0);
            core::ptr::addr_of_mut!((*ptr).comb_prev).write(0);
            core::ptr::addr_of_mut!((*ptr).nco_a).write(0);
            core::ptr::addr_of_mut!((*ptr).nco_b).write(0x4000_0000);
            core::ptr::addr_of_mut!((*ptr).inc_a).write(0);
            core::ptr::addr_of_mut!((*ptr).inc_b).write(0);
            core::ptr::addr_of_mut!((*ptr).lfsr).write(0xACE1);
            core::ptr::addr_of_mut!((*ptr).bram_latch).write(0x80);
            core::ptr::addr_of_mut!((*ptr).prev_dac_code).write(0x80);
            core::ptr::addr_of_mut!((*ptr).pdm_fb_bit).write(1);
            core::ptr::addr_of_mut!((*ptr).ring_state).write(0b101);
            core::ptr::addr_of_mut!((*ptr).sample_rate).write(sr);
            core::ptr::addr_of_mut!((*ptr).inv_sample_rate).write(1.0_f32 / sr);
            core::ptr::addr_of_mut!((*ptr).oversample).write(oversample);
            core::ptr::addr_of_mut!((*ptr).freq_hz).write(110.0_f32);
            core::ptr::addr_of_mut!((*ptr).detune_ratio).write(1.005_f32);
            core::ptr::addr_of_mut!((*ptr).pwm_thresh).write(0x8000);
            core::ptr::addr_of_mut!((*ptr).die_stress).write(0.0_f32);
            core::ptr::addr_of_mut!((*ptr).r2r_mismatch).write(0.02_f32);
            core::ptr::addr_of_mut!((*ptr).hard_sync_b).write(false);
            core::ptr::addr_of_mut!((*ptr).lut_xor_mask).write(0);
            core::ptr::addr_of_mut!((*ptr).sd_err1).write(0);
            core::ptr::addr_of_mut!((*ptr).sd_err2).write(0);
            core::ptr::addr_of_mut!((*ptr).svf_ic1eq).write(0.0_f32);
            core::ptr::addr_of_mut!((*ptr).svf_ic2eq).write(0.0_f32);
            core::ptr::addr_of_mut!((*ptr).svf_g).write(0.45_f32);
            core::ptr::addr_of_mut!((*ptr).svf_k).write(1.35_f32);
            core::ptr::addr_of_mut!((*ptr).dc_x1).write(0.0_f32);
            core::ptr::addr_of_mut!((*ptr).dc_y1).write(0.0_f32);

            let osc = &mut *ptr;
            osc.recompute_clocks_and_filter();
        }
    }

    /// Convenience constructor for tests and standalone hosts.
    pub fn new(sample_rate: f32) -> Self {
        let mut slot = MaybeUninit::<Self>::uninit();
        Self::init_in_place(&mut slot, sample_rate);
        // SAFETY: `init_in_place` initialized all fields.
        unsafe { slot.assume_init() }
    }

    /// Loads one of the 5 built-in clean-room bitstream cartridges (`0..=4`).
    pub fn load_preset(&mut self, preset_index: usize) {
        self.bitstream = match preset_index % 5 {
            0 => preset_super_nco_saw(),
            1 => preset_walsh_spectral(),
            2 => preset_carry_fault_folder(),
            3 => preset_bram_address_scrambler(),
            _ => preset_ring_chaos_shift(),
        };
    }

    // Rebase every word on the cartridge, never on the previous edit.
    // Rotate by slice so all eight lamp bits reach the active low rows even
    // where pins I2 and I3 are tied low. Leave wiring and carry units intact.
    fn rewrite(&mut self, program: u8, word: u8) {
        self.load_preset(program as usize);
        if word == 0 {
            return;
        }
        for (i, c) in self.bitstream.clbs.iter_mut().enumerate() {
            if c.flags & CLB_CARRY_EN == 0 && c.lut4 != LUT4_ZERO {
                let bits = word.rotate_right(i as u32);
                c.lut4 ^= u16::from_le_bytes([bits, bits.reverse_bits()]);
            }
        }
    }

    pub fn set_frequency(&mut self, freq_hz: f32) {
        self.freq_hz = freq_hz.clamp(0.1_f32, 20_000.0_f32);
        self.recompute_increments();
    }

    pub fn set_detune_ratio(&mut self, ratio: f32) {
        self.detune_ratio = ratio.clamp(0.125_f32, 16.0_f32);
        self.recompute_increments();
    }

    pub fn set_pulse_width(&mut self, pw: f32) {
        let clamped = pw.clamp(0.02_f32, 0.98_f32);
        self.pwm_thresh = (clamped * 65_535.0_f32) as u16;
    }

    /// Sets core undervoltage / carry-starvation timing stress (`0.0..1.0`).
    pub fn set_die_stress(&mut self, stress: f32) {
        self.die_stress = stress.clamp(0.0_f32, 1.0_f32);
    }

    /// Sets chip clock oversampling factor (`4..=32`, e.g. `16` = 768 kHz @ 48 kHz).
    pub fn set_oversample(&mut self, factor: u8) {
        self.oversample = factor.clamp(4, 32);
        self.recompute_clocks_and_filter();
    }

    pub fn set_hard_sync(&mut self, enabled: bool) {
        self.hard_sync_b = enabled;
    }

    pub fn set_lut_xor_mask(&mut self, mask: u16) {
        self.lut_xor_mask = mask;
    }

    pub fn set_r2r_mismatch(&mut self, mismatch: f32) {
        self.r2r_mismatch = mismatch.clamp(-0.25_f32, 0.25_f32);
    }

    fn recompute_increments(&mut self) {
        let chip_clock_inv = self.inv_sample_rate / (self.oversample as f32);
        // 2^32 = 4_294_967_296.0_f32
        let norm_a = (self.freq_hz * chip_clock_inv).clamp(0.0_f32, 0.49_f32);
        let norm_b = (self.freq_hz * self.detune_ratio * chip_clock_inv).clamp(0.0_f32, 0.49_f32);
        self.inc_a = (norm_a * 4_294_967_296.0_f32) as u32;
        self.inc_b = (norm_b * 4_294_967_296.0_f32) as u32;
    }

    fn recompute_clocks_and_filter(&mut self) {
        self.recompute_increments();
        // Reconstruction lowpass cutoff tracks ~0.40 * Nyquist (e.g. ~9.6 kHz @ 48 kHz)
        let fc = (0.40_f32 * 0.5_f32 * self.sample_rate).min(20_000.0_f32);
        self.svf_g = fast_tan_pi(fc * self.inv_sample_rate);
        self.svf_k = 1.35_f32; // Slightly warm Butterworth-like analog reconstruction knee
    }

    /// Executes one hardware master-clock cycle of the simulated FPGA die
    /// and returns the instantaneous analog DAC pad voltage in `[-1.0, 1.0]`.
    #[inline]
    pub fn step_chip_clock(&mut self) -> f32 {
        // 1. Advance dual 32-bit hard NCO spines
        let (next_a, carry_a) = self.nco_a.overflowing_add(self.inc_a);
        self.nco_a = next_a;
        if self.hard_sync_b && carry_a {
            self.nco_b = 0;
        } else {
            self.nco_b = self.nco_b.wrapping_add(self.inc_b);
        }

        // 2. Clock 16-bit maximal-length Galois LFSR (poly x^16 + x^14 + x^13 + x^11 + 1)
        let lsb = self.lfsr & 1;
        self.lfsr >>= 1;
        if lsb != 0 {
            self.lfsr ^= 0xB400;
        }

        // 3. Step unclocked 3-inverter ring node with LFSR/stress jitter perturbation
        let inv0 = ((self.ring_state >> 2) & 1) ^ 1;
        let jitter = if self.die_stress > 0.15_f32 {
            (lsb as u8) & ((self.nco_a >> 31) as u8)
        } else {
            0
        };
        self.ring_state = ((self.ring_state << 1) | (inv0 ^ jitter)) & 0b111;
        let ring_bit = (self.ring_state & 1) as u64;

        // 4. Assemble fixed peripheral wires [0..31] on the 64-bit die bus
        let nco_a_hi16 = ((self.nco_a >> 16) as u64) & 0xFFFF;
        let nco_b_hi8 = ((self.nco_b >> 24) as u64) & 0xFF;
        let pwm_bit = u64::from((nco_a_hi16 as u16) < self.pwm_thresh);
        let bram_msb = u64::from((self.bram_latch >> 7) & 1);

        let periph_bus: u64 = nco_a_hi16
            | (nco_b_hi8 << WIRE_NCO_B_BASE)
            | (1_u64 << WIRE_CONST_1)
            | (u64::from(carry_a) << WIRE_NCO_A_CARRY)
            | (pwm_bit << WIRE_PWM_CMP)
            | (u64::from(lsb) << WIRE_LFSR_OUT)
            | (bram_msb << WIRE_BRAM_MSB)
            | (u64::from(self.pdm_fb_bit & 1) << WIRE_PDM_FB)
            | (ring_bit << WIRE_RING_NODE);

        // Preserve previous CLB outputs on wires [32..63] for feedback routing
        let mut working_bus = periph_bus | (self.bus & 0xFFFF_FFFF_0000_0000);

        // Critical carry-chain budget before undervolted timing violation drops carry
        let max_carry_budget: u16 = if self.die_stress <= 0.001_f32 {
            u16::MAX
        } else {
            let scaled = (1.0_f32 - self.die_stress) * 32.0_f32;
            (scaled as u16).max(1)
        };

        // 5. Two delta-propagation passes across the 32 CLBs to settle combinational networks
        let mut comb_clbs: u32 = 0;
        let passes = if self.die_stress > 0.65_f32 { 1 } else { 2 };

        for _pass in 0..passes {
            let mut carry_chain: u8 = 0;
            let mut carry_cost_acc: u16 = 0;
            comb_clbs = 0;

            for i in 0..NUM_CLBS {
                let cfg = &self.bitstream.clbs[i];
                let i0 = ((working_bus >> (cfg.inputs[0] & 63)) & 1) as u8;
                let i1 = ((working_bus >> (cfg.inputs[1] & 63)) & 1) as u8;
                let i2 = ((working_bus >> (cfg.inputs[2] & 63)) & 1) as u8;
                let i3 = ((working_bus >> (cfg.inputs[3] & 63)) & 1) as u8;

                let comb_bit: u8 = if (cfg.flags & CLB_CARRY_EN) != 0 {
                    // Dedicated FPGA ripple-carry full-adder slice
                    carry_cost_acc = carry_cost_acc.saturating_add(u16::from(cfg.skew_cost.max(1)));
                    let cin = if carry_cost_acc > max_carry_budget {
                        // Starved carry fault: timing violation truncates carry chain!
                        0
                    } else {
                        carry_chain
                    };
                    let sum = i0 ^ i1 ^ cin;
                    carry_chain = (i0 & i1) | (cin & (i0 ^ i1));
                    sum
                } else {
                    carry_chain = 0;
                    carry_cost_acc = 0;
                    let idx = i0 | (i1 << 1) | (i2 << 2) | (i3 << 3);
                    let eff_lut = cfg.lut4 ^ self.lut_xor_mask;
                    ((eff_lut >> idx) & 1) as u8
                };

                comb_clbs |= u32::from(comb_bit) << i;

                // Combinational slices update the live wire matrix immediately;
                // registered DFF slices drive the wire matrix from `dff_reg` until clock edge.
                let wire_bit = if (cfg.flags & CLB_USE_DFF) != 0 {
                    ((self.dff_reg >> i) & 1) as u64
                } else {
                    u64::from(comb_bit)
                };
                let wire_mask = 1_u64 << (32 + i);
                if wire_bit != 0 {
                    working_bus |= wire_mask;
                } else {
                    working_bus &= !wire_mask;
                }
            }
        }

        // 6. Rising clock edge: latch D-Flip-Flops (with optional CE & hard-sync reset)
        // All clock enables sample the same pre-edge bus, even when a
        // lower-numbered register drives a higher-numbered enable.
        let pre_edge_bus = working_bus;
        let prev_comb_clbs = (self.comb_prev >> 32) as u32;
        for i in 0..NUM_CLBS {
            let cfg = &self.bitstream.clbs[i];
            if (cfg.flags & CLB_USE_DFF) != 0 {
                if (cfg.flags & CLB_SYNC_RESET) != 0 && carry_a {
                    self.dff_reg &= !(1_u64 << i);
                } else {
                    let ce_ok = if (cfg.flags & CLB_DFF_CE_I3) != 0 {
                        let i3 = (pre_edge_bus >> (cfg.inputs[3] & 63)) & 1;
                        i3 != 0
                    } else {
                        true
                    };

                    if ce_ok {
                        let d_bit = (comb_clbs >> i) & 1;
                        let toggled = ((comb_clbs ^ prev_comb_clbs) >> i) & 1;
                        // Under severe die stress, late-arriving transitions can violate DFF setup time
                        let setup_fault = self.die_stress > 0.55_f32
                            && toggled != 0
                            && ((self.lfsr as u32) & 7) == 0;
                        if !setup_fault {
                            if d_bit != 0 {
                                self.dff_reg |= 1_u64 << i;
                            } else {
                                self.dff_reg &= !(1_u64 << i);
                            }
                        }
                    }
                }

                // Update wire [32 + i] after DFF clock edge
                let q_bit = (self.dff_reg >> i) & 1;
                let wire_mask = 1_u64 << (32 + i);
                if q_bit != 0 {
                    working_bus |= wire_mask;
                } else {
                    working_bus &= !wire_mask;
                }
            }
        }

        self.comb_prev = (u64::from(comb_clbs)) << 32;
        self.bus = working_bus;

        // 7. Synchronous 64x8 Hard BRAM read addressed by 6 selected die wires
        let mut bram_addr: usize = 0;
        for b in 0..6 {
            let w = self.bitstream.bram_addr_wires[b] & 63;
            bram_addr |= (((self.bus >> w) & 1) as usize) << b;
        }
        self.bram_latch = self.bram[bram_addr & 63];

        // 8. Gather 8 I/O output pads into an 8-bit unsigned code (`0..=255`)
        let mut pad_code: u8 = 0;
        for b in 0..8 {
            let w = self.bitstream.out_pads[b] & 63;
            pad_code |= (((self.bus >> w) & 1) as u8) << b;
        }
        if self.bitstream.mix_bram_to_pads {
            pad_code ^= self.bram_latch;
        }

        // 9. Hardware I/O Bank DAC conversion
        let dac_out = match self.bitstream.dac_mode {
            DacMode::SigmaDelta1Bit => {
                // Map 0..255 -> signed Q16 target in [-32768, +32768]
                let target_q16 = ((i32::from(pad_code)) * 257) - 32_768;
                // 2nd-order error-feedback noise shaper: H(z) = (1 - z^-1)^2
                let shaped = target_q16
                    .saturating_add(self.sd_err1.saturating_mul(2))
                    .saturating_sub(self.sd_err2);
                let quant_q16 = if shaped >= 0 {
                    self.pdm_fb_bit = 1;
                    32_768_i32
                } else {
                    self.pdm_fb_bit = 0;
                    -32_768_i32
                };
                let err = (shaped - quant_q16).clamp(-65_536, 65_536);
                self.sd_err2 = self.sd_err1;
                self.sd_err1 = err;
                if self.pdm_fb_bit != 0 {
                    1.0_f32
                } else {
                    -1.0_f32
                }
            }
            DacMode::R2rLadder8Bit => {
                // Discrete 8-bit R-2R ladder with MSB trim error + major-carry glitch energy
                let msb = f32::from((pad_code >> 7) & 1);
                let lower = f32::from(pad_code & 0x7F) / 128.0_f32; // [0, 127/128]
                let msb_weight = 1.0_f32 + self.r2r_mismatch;
                let raw_unipolar = (msb * msb_weight + lower) / (1.0_f32 + msb_weight.max(0.5_f32));
                let bipolar = raw_unipolar * 2.0_f32 - 1.0_f32;

                // Major-carry transition glitch (`0x7F <-> 0x80` flips all 8 pad switches at once)
                let flipped_bits = (pad_code ^ self.prev_dac_code).count_ones() as f32;
                let glitch = if flipped_bits >= 6.0_f32 {
                    let sign = if pad_code >= 0x80 { -1.0_f32 } else { 1.0_f32 };
                    sign * (flipped_bits * 0.012_f32) * (0.25_f32 + self.die_stress)
                } else {
                    0.0_f32
                };
                (bipolar + glitch).clamp(-1.2_f32, 1.2_f32)
            }
        };

        self.prev_dac_code = pad_code;
        dac_out
    }

    /// Renders one audio-rate sample by clocking the FPGA die `oversample` times,
    /// applying CIC boxcar pre-decimation, TPT 2-pole SVF reconstruction, and DC blocking.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        let ticks = self.oversample.max(1);
        let mut acc = 0.0_f32;
        for _ in 0..ticks {
            acc += self.step_chip_clock();
        }
        let cic_avg = acc / (ticks as f32);

        // Zero-delay-feedback TPT 2-pole State Variable Lowpass Reconstruction Filter
        let g = self.svf_g;
        let k = self.svf_k;
        let a1 = 1.0_f32 / (1.0_f32 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;

        let v3 = cic_avg - self.svf_ic2eq;
        let v1 = a1 * self.svf_ic1eq + a2 * v3;
        let v2 = self.svf_ic2eq + a2 * self.svf_ic1eq + a3 * v3;

        self.svf_ic1eq = flush_subnormal(2.0_f32 * v1 - self.svf_ic1eq);
        self.svf_ic2eq = flush_subnormal(2.0_f32 * v2 - self.svf_ic2eq);

        // 1-pole highpass DC blocker (R = 0.9992_f32 -> ~6 Hz @ 48 kHz)
        let dc_out = v2 - self.dc_x1 + 0.9992_f32 * self.dc_y1;
        self.dc_x1 = v2;
        self.dc_y1 = flush_subnormal(dc_out);

        dc_out.clamp(-1.25_f32, 1.25_f32)
    }

    /// Processes a block of audio samples (e.g. Leviathan's 64-frame DSP quantum).
    pub fn process_block(&mut self, out: &mut [f32]) {
        for sample in out.iter_mut() {
            *sample = self.next_sample();
        }
    }
}

// ============================================================================
// Default 64x8 Hard BRAM Wave/Transfer Table & Clean-Room Bitstream Cartridges
// ============================================================================

/// Generates a clean-room 64-byte folded-harmonic transfer table without `libm`.
pub const fn default_sine_fold_bram() -> [u8; BRAM_BYTES] {
    let mut tbl = [0_u8; BRAM_BYTES];
    let mut i = 0;
    while i < BRAM_BYTES {
        // Parabolic 1st/3rd harmonic wave shape in integer arithmetic (0..255)
        let phase = (i as i32) * 4 - 128; // [-128, +124]
        let abs_p = if phase < 0 { -phase } else { phase };
        let tri = 64 - abs_p; // [-64, +64]
        let abs_tri = if tri < 0 { -tri } else { tri };
        let shaped = (tri * (192 - abs_tri)) / 96;
        let raw = shaped + 128;
        let clamped = if raw < 0 {
            0
        } else if raw > 255 {
            255
        } else {
            raw
        };
        tbl[i] = clamped as u8;
        i += 1;
    }
    tbl
}

/// Preset 0: Dual-NCO 8-Bit CLB Ripple-Carry Super-Saw -> 1-Bit Sigma-Delta PDM DAC.
pub const fn preset_super_nco_saw() -> FpgaBitstream {
    let mut clbs = [ClbConfig::PASSTHROUGH_ZERO; NUM_CLBS];
    // CLBs 0..8: 8-bit hardware ripple-carry adder summing NCO_A[8..15] + NCO_B[0..7]
    let mut b = 0;
    while b < 8 {
        clbs[b] = ClbConfig {
            lut4: LUT4_XOR3,
            inputs: [
                WIRE_NCO_A_BASE + 8 + (b as u8),
                WIRE_NCO_B_BASE + (b as u8),
                WIRE_CONST_0,
                WIRE_CONST_0,
            ],
            flags: CLB_CARRY_EN,
            skew_cost: 2,
        };
        b += 1;
    }
    FpgaBitstream {
        clbs,
        bram_addr_wires: [10, 11, 12, 13, 14, 15],
        out_pads: [32, 33, 34, 35, 36, 37, 38, 39],
        mix_bram_to_pads: false,
        dac_mode: DacMode::SigmaDelta1Bit,
    }
}

/// Preset 1: Walsh-Rademacher Gray-Code Boolean Spectral Synthesizer (1-Bit PDM).
pub const fn preset_walsh_spectral() -> FpgaBitstream {
    let mut clbs = [ClbConfig::PASSTHROUGH_ZERO; NUM_CLBS];
    // CLBs 0..8 convert binary phase bits [8..15] into Walsh-Paley functions gated by PWM_CMP
    let mut b = 0;
    while b < 8 {
        let next_bit = if b < 7 {
            WIRE_NCO_A_BASE + 9 + (b as u8)
        } else {
            WIRE_PWM_CMP
        };
        clbs[b] = ClbConfig {
            // MUX2: when PWM_CMP is high, output Gray XOR (`I0 ^ I1`), else `I0 ^ NCO_B`
            lut4: 0x9666,
            inputs: [
                WIRE_NCO_A_BASE + 8 + (b as u8),
                next_bit,
                WIRE_NCO_B_BASE + (b as u8),
                WIRE_PWM_CMP,
            ],
            flags: CLB_USE_DFF,
            skew_cost: 1,
        };
        b += 1;
    }
    FpgaBitstream {
        clbs,
        bram_addr_wires: [10, 11, 12, 13, 14, 15],
        out_pads: [32, 33, 34, 35, 36, 37, 38, 39],
        mix_bram_to_pads: false,
        dac_mode: DacMode::SigmaDelta1Bit,
    }
}

/// Preset 2: Carry-Chain Wavefolder (CLB XOR Inverters + Ripple Adder with Starved-Carry Stress).
pub const fn preset_carry_fault_folder() -> FpgaBitstream {
    let mut clbs = [ClbConfig::PASSTHROUGH_ZERO; NUM_CLBS];
    // CLBs 0..8: conditionally invert NCO_A[7..14] by NCO_A_MSB (triangle fold)
    let mut b = 0;
    while b < 8 {
        clbs[b] = ClbConfig {
            lut4: LUT4_XOR2,
            inputs: [
                WIRE_NCO_A_BASE + 7 + (b as u8),
                WIRE_NCO_A_MSB,
                WIRE_CONST_0,
                WIRE_CONST_0,
            ],
            flags: 0,
            skew_cost: 1,
        };
        // CLBs 8..16: full-adder chain folding triangle against PWM-XORed NCO_B
        clbs[8 + b] = ClbConfig {
            lut4: LUT4_XOR3,
            inputs: [
                WIRE_CLB_BASE + (b as u8),
                WIRE_NCO_B_BASE + (b as u8),
                WIRE_PWM_CMP,
                WIRE_CONST_0,
            ],
            flags: CLB_CARRY_EN,
            skew_cost: 4, // Heavy carry path so `die_stress` induces dramatic carry-drop folds
        };
        b += 1;
    }
    FpgaBitstream {
        clbs,
        bram_addr_wires: [40, 41, 42, 43, 44, 45],
        out_pads: [40, 41, 42, 43, 44, 45, 46, 47],
        mix_bram_to_pads: false,
        dac_mode: DacMode::R2rLadder8Bit,
    }
}

/// Preset 3: BRAM Address-Line XOR Scrambler -> 8-Bit R-2R Pad Ladder DAC.
pub const fn preset_bram_address_scrambler() -> FpgaBitstream {
    let mut clbs = [ClbConfig::PASSTHROUGH_ZERO; NUM_CLBS];
    // CLBs 0..6 permute and conditionally XOR the 6 BRAM address lines using NCO_B & PWM_CMP
    let mut b = 0;
    while b < 6 {
        clbs[b] = ClbConfig {
            lut4: LUT4_MUX2, // PWM_CMP ? (NCO_A ^ NCO_B) : NCO_A
            inputs: [
                WIRE_NCO_A_BASE + 10 + (b as u8),
                WIRE_CLB_BASE + 8 + (b as u8),
                WIRE_PWM_CMP,
                WIRE_CONST_0,
            ],
            flags: 0,
            skew_cost: 1,
        };
        clbs[8 + b] = ClbConfig {
            lut4: LUT4_XOR2,
            inputs: [
                WIRE_NCO_A_BASE + 10 + (b as u8),
                WIRE_NCO_B_BASE + 2 + (b as u8),
                WIRE_CONST_0,
                WIRE_CONST_0,
            ],
            flags: 0,
            skew_cost: 1,
        };
        b += 1;
    }
    FpgaBitstream {
        clbs,
        bram_addr_wires: [32, 33, 34, 35, 36, 37],
        // Zero pad wires so `mix_bram_to_pads` outputs pure scrambled BRAM byte to R-2R DAC
        out_pads: [WIRE_CONST_0; 8],
        mix_bram_to_pads: true,
        dac_mode: DacMode::R2rLadder8Bit,
    }
}

/// Preset 4: Cross-Coupled LUT4 Ring-Chaos + Clock-Enabled DFF Shift Register.
pub const fn preset_ring_chaos_shift() -> FpgaBitstream {
    let mut clbs = [ClbConfig::PASSTHROUGH_ZERO; NUM_CLBS];
    // CLBs 0..4: unclocked asynchronous Boolean ring coupled to NCO_A_MSB, PDM_FB, and RING_NODE
    clbs[0] = ClbConfig {
        lut4: LUT4_XNOR2,
        inputs: [
            WIRE_CLB_BASE + 3,
            WIRE_NCO_A_MSB,
            WIRE_CONST_0,
            WIRE_CONST_0,
        ],
        flags: 0,
        skew_cost: 2,
    };
    clbs[1] = ClbConfig {
        lut4: LUT4_XOR3,
        inputs: [WIRE_CLB_BASE, WIRE_NCO_B_MSB, WIRE_RING_NODE, WIRE_CONST_0],
        flags: 0,
        skew_cost: 2,
    };
    clbs[2] = ClbConfig {
        lut4: LUT4_MUX2,
        inputs: [WIRE_CLB_BASE + 1, WIRE_LFSR_OUT, WIRE_PWM_CMP, WIRE_CONST_0],
        flags: 0,
        skew_cost: 2,
    };
    clbs[3] = ClbConfig {
        lut4: LUT4_XOR2,
        inputs: [WIRE_CLB_BASE + 2, WIRE_PDM_FB, WIRE_CONST_0, WIRE_CONST_0],
        flags: 0,
        skew_cost: 2,
    };

    // CLBs 8..16: 8-stage DFF shift register clocked only when NCO_A bit 11 is high (`DFF_CE_I3`)
    let mut s = 0;
    while s < 8 {
        let src = if s == 0 {
            WIRE_CLB_BASE + 3
        } else {
            WIRE_CLB_BASE + 8 + ((s - 1) as u8)
        };
        clbs[8 + s] = ClbConfig {
            lut4: LUT4_I0,
            inputs: [src, WIRE_CONST_0, WIRE_CONST_0, WIRE_NCO_A_BASE + 11],
            flags: CLB_USE_DFF | CLB_DFF_CE_I3 | CLB_SYNC_RESET,
            skew_cost: 1,
        };
        s += 1;
    }

    FpgaBitstream {
        clbs,
        bram_addr_wires: [40, 41, 42, 43, 44, 45],
        out_pads: [40, 41, 42, 43, 44, 45, 46, 47],
        mix_bram_to_pads: false,
        dac_mode: DacMode::SigmaDelta1Bit,
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::size_of;

    #[test]
    fn stack_safety_and_compact_struct_budget() {
        // Must stay tiny so multiple voices fit comfortably inside Leviathan's < 262_144 B SynthRack
        let sz = size_of::<FpgaChipOsc>();
        assert!(
            sz < 640,
            "FpgaChipOsc exceeded compact size budget: {sz} bytes"
        );
    }

    #[test]
    fn all_five_bitstreams_produce_bounded_ac_audio() {
        for preset in 0..5 {
            let mut osc = FpgaChipOsc::new(48_000.0_f32);
            osc.load_preset(preset);
            osc.set_frequency(220.0_f32);
            osc.set_detune_ratio(1.502_f32);
            osc.set_pulse_width(0.37_f32);
            osc.set_die_stress(0.25_f32);

            let mut block = [0.0_f32; 64];
            let mut energy = 0.0_f32;
            let mut peak = 0.0_f32;

            // Render 32 x 64-frame blocks (2,048 samples @ 48 kHz)
            for _ in 0..32 {
                osc.process_block(&mut block);
                for &s in &block {
                    assert!(s.is_finite(), "Non-finite sample on preset {preset}");
                    assert!(
                        f32_abs(s) <= 1.25_f32,
                        "Out-of-bounds sample {s} on preset {preset}"
                    );
                    energy += s * s;
                    if f32_abs(s) > peak {
                        peak = f32_abs(s);
                    }
                }
            }

            assert!(
                energy > 1.0_f32 && peak > 0.05_f32,
                "Preset {preset} produced silent/stuck output (energy={energy}, peak={peak})"
            );
        }
    }

    #[test]
    fn carry_starvation_stress_alters_ripple_adder_spectrum() {
        let mut clean = FpgaChipOsc::new(48_000.0_f32);
        clean.load_preset(2); // Carry-Chain Wavefolder
        clean.set_frequency(110.0_f32);
        clean.set_die_stress(0.0_f32);

        let mut starved = FpgaChipOsc::new(48_000.0_f32);
        starved.load_preset(2);
        starved.set_frequency(110.0_f32);
        starved.set_die_stress(0.85_f32);

        let mut diff_energy = 0.0_f32;
        for _ in 0..512 {
            let a = clean.next_sample();
            let b = starved.next_sample();
            let d = a - b;
            diff_energy += d * d;
        }
        assert!(
            diff_energy > 0.5_f32,
            "Die stress should truncate carry propagation and alter output waveform (diff={diff_energy})"
        );
    }

    #[test]
    fn custom_lut4_and_dff_hard_sync_behave_deterministically() {
        let mut osc_a = FpgaChipOsc::new(48_000.0_f32);
        let mut osc_b = FpgaChipOsc::new(48_000.0_f32);
        osc_a.load_preset(4);
        osc_b.load_preset(4);
        osc_a.set_hard_sync(true);
        osc_b.set_hard_sync(true);
        osc_a.set_lut_xor_mask(0x0F0F);
        osc_b.set_lut_xor_mask(0x0F0F);

        for _ in 0..256 {
            assert_eq!(
                osc_a.next_sample().to_bits(),
                osc_b.next_sample().to_bits(),
                "Chip simulation must be bit-exact across identical runs for offline export parity"
            );
        }
    }
}
#[test]
fn clock_enables_ignore_register_order() {
    fn edge(clk: usize, enabled: usize) -> (u64, u64) {
        let mut c = FpgaChipOsc::new(48000.);
        c.bitstream.clbs = [ClbConfig::PASSTHROUGH_ZERO; 32];
        let one = ClbConfig {
            lut4: LUT4_I0,
            inputs: [WIRE_CONST_1; 4],
            flags: CLB_USE_DFF,
            skew_cost: 0,
        };
        c.bitstream.clbs[clk] = one;
        c.bitstream.clbs[enabled] = ClbConfig {
            inputs: [WIRE_CONST_1, WIRE_CONST_1, WIRE_CONST_1, (32 + clk) as u8],
            flags: CLB_USE_DFF | CLB_DFF_CE_I3,
            ..one
        };
        c.step_chip_clock();
        let a = c.dff_reg >> enabled & 1;
        c.step_chip_clock();
        (a, c.dff_reg >> enabled & 1)
    }

    assert_eq!(edge(0, 1), (0, 1));
    assert_eq!(edge(1, 0), (0, 1));
}

pub const PROGRAMS: [&str; 5] = [
    "Super NCO saw",
    "Walsh spectral",
    "Carry fault folder",
    "BRAM scrambler",
    "Ring chaos",
];
pub const LABELS: [&str; 8] = [
    "Die stress",
    "NCO B ratio",
    "Pulse width",
    "Ladder mismatch",
    "LUT XOR",
    "Attack",
    "Release",
    "Level",
];
pub const BASE: [f32; 8] = [0.05, 0.25, 0.5, 0.04, 0., 0.12, 0.35, 0.55];
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Patch {
    pub values: [f32; 8],
    pub program: u8,
    pub sync: u8,
    pub rewrite: bool,
    /// Zero uses the routed bus. 1–5 tap a Muse lamp bank directly.
    pub bank: u8,
}
impl Patch {
    pub fn sanitized(mut self) -> Self {
        self.program = self.program.min(4);
        self.sync = self.sync.min(1);
        self.bank = self.bank.min(5);
        for (x, b) in self.values.iter_mut().zip(BASE) {
            *x = if x.is_finite() { x.clamp(0., 1.) } else { b };
        }
        self
    }
}
#[derive(Default, Clone, Debug)]
pub(crate) struct Voice {
    pub(crate) lut_high: bool,
    pub(crate) lut_word: u8,
    chip: Option<FpgaChipOsc>,
    program: Option<(u8, u8)>,
    previous: f32,
    bridge: f32,
    blend: f32,
    level: f32,
    velocity: f32,
}
impl Voice {
    pub(crate) fn play(
        &mut self,
        hz: f32,
        sr: f32,
        gate: bool,
        hit: Option<f32>,
        patch: Patch,
        knobs: &[f32; 8],
        neutral: &[f32; 8],
        depth: f32,
    ) -> f32 {
        if let Some(v) = hit {
            self.velocity = v;
        }
        if !gate && hit.is_none() {
            self.velocity = 0.;
        }
        if self.velocity == 0. && self.level < 1e-6 {
            self.level = 0.;
            return 0.;
        }
        let mut values = patch.values;
        for ((x, k), n) in values.iter_mut().zip(knobs).zip(neutral) {
            let delta = if k < n {
                (*k - *n) * *x / n.max(1e-6)
            } else {
                (*k - *n) * (1. - *x) / (1. - *n).max(1e-6)
            };
            *x = (*x + depth * delta).clamp(0., 1.);
        }
        let [stress, ratio, width, mismatch, mask, attack, release, level] = values;
        let osc = self.chip.get_or_insert_with(|| FpgaChipOsc::new(sr));
        if osc.sample_rate != sr {
            osc.sample_rate = sr;
            osc.inv_sample_rate = 1. / sr;
            osc.set_oversample(8);
        }
        let word = if patch.rewrite { self.lut_word } else { 0 };
        let key = (patch.program, word);
        if self.program != Some(key) {
            osc.rewrite(patch.program, word);
            if self.program.is_some() && self.level > 0. {
                self.bridge = self.previous;
                self.blend = 1.;
            }
            self.program = Some(key);
        }
        osc.set_frequency(hz);
        osc.set_detune_ratio(0.5 + ratio * 2.);
        osc.set_hard_sync(patch.sync != 0);
        osc.set_die_stress(stress);
        osc.set_pulse_width(width);
        osc.set_lut_xor_mask((mask * 65535. + 0.5) as u16);
        osc.set_r2r_mismatch(mismatch * 0.25);
        let t = if self.velocity > self.level {
            0.002 + attack * attack * 0.6
        } else {
            0.005 + release * release * 0.8
        };
        self.level += (self.velocity - self.level) / (sr * t);
        let sample = osc.next_sample();
        self.previous = if self.blend > 0. {
            let output = sample + (self.bridge - sample) * self.blend;
            self.blend = (self.blend - 1. / (sr * 0.002)).max(0.);
            output
        } else {
            sample
        };
        self.previous * self.level * level
    }
}

#[test]
fn all_words_rebase_without_changing_wires_or_carry_logic() {
    let mut chip = FpgaChipOsc::new(48000.);
    for program in 0..5 {
        chip.load_preset(program);
        let original = chip.bitstream.clbs;
        for word in 1..=255 {
            chip.rewrite(program as u8, word);
            let changed = chip.bitstream.clbs;
            assert_eq!(original != changed, program != 0);
            for (before, after) in original.iter().zip(changed) {
                assert_eq!(before.inputs, after.inputs);
                assert_eq!(before.flags, after.flags);
                if before.flags & CLB_CARRY_EN != 0 {
                    assert_eq!(*before, after);
                }
            }
            chip.rewrite(program as u8, word);
            assert_eq!(changed, chip.bitstream.clbs);
        }
        chip.rewrite(program as u8, 0);
        assert_eq!(original, chip.bitstream.clbs);
    }
}
