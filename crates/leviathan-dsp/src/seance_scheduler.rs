// SPDX-License-Identifier: BSD-3-Clause
//! Bounded slices of one spectral frame, using the row's existing 64-sample deadline.
//!
//! All loops proportional to FFT size are resumable. Work units weight expensive
//! spectral bins more heavily than FFT butterflies; they are an algorithmic bound,
//! not a claim about wall-clock execution time on an arbitrary audio device.

// The spectral hot path uses target-gated hardware square root. The public crate
// helper remains portable so unrelated ByteBus engines retain their numerics.
use super::math::sqrt_f32;
use super::*;
use crate::spectral_canvas::SpectralCanvasImage;

const MAX_UNIT_COST: usize = 6;
const GATE_SLOT: usize = MAX_ROW_EXPANDERS - 1;

// Every supported FFT size is a power-of-two divisor of MAX_FFT_SIZE. Sampling
// this immutable table at the corresponding stride gives exactly the former
// per-row twiddles, without another 16 KiB in each row or setup-time generation.
static FFT_TWIDDLES: [[f32; 2]; MAX_FFT_SIZE / 2] = build_fft_twiddles();

const fn build_fft_twiddles() -> [[f32; 2]; MAX_FFT_SIZE / 2] {
    let mut table = [[0.0; 2]; MAX_FFT_SIZE / 2];
    let mut k = 0;
    while k < table.len() {
        let (sin, cos) = sin_cos_turns(k as f32 / MAX_FFT_SIZE as f32);
        table[k] = [cos, sin];
        k += 1;
    }
    table
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Idle,
    Load,
    ForwardA,
    ForwardB,
    Expand,
    Mirror,
    Reverse,
    Inverse,
    OverlapAdd,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SpectralJob {
    stage: Stage,
    cursor: usize,
    fft_len: usize,
    input_start: usize,
    output_start: usize,
    frame_index: u64,
    sample_rate: f32,
    seed: u16,
    need_b: bool,
    chain: [ExpanderSpec; MAX_ROW_EXPANDERS],
    slot: usize,
    phase: u8,
    freeze_slot: Option<usize>,
    freeze_capture: bool,
    gate_freeze: bool,
    gate_recapture: bool,
    gate_release_ms: f32,
    accum: f32,
    maximum: f32,
    power_in: f32,
    power_out: f32,
    gain: f32,
    band_power: [f32; 8],
    band_counts: [u16; 8],
    mask: Option<u8>,
    pub(super) work_per_sample: usize,
    pub(super) last_slice_work: usize,
    pub(super) samples_left: usize,
}

impl SpectralJob {
    pub(super) fn is_idle(&self) -> bool {
        self.stage == Stage::Idle
    }
}

impl SeanceRow {
    pub(super) fn begin_spectral_hop(
        &mut self,
        sample_rate: f32,
        core: SeanceCoreParams,
        chain: &[ExpanderSpec],
    ) {
        debug_assert!(self.job.is_idle(), "spectral job exceeded its deadline");
        let n = self.size.samples();
        let bins = self.size.bins();
        let mut specs = [ExpanderSpec::Bypassed; MAX_ROW_EXPANDERS];
        let count = chain.len().min(MAX_ROW_EXPANDERS);
        specs[..count].copy_from_slice(&chain[..count]);
        let gate = &mut self.freeze_gate;
        let held = self.job.gate_freeze && self.freeze_owners.iter().zip(&self.freezes)
            .any(|(owner, state)| *owner == Some(GATE_SLOT) && state.held_mix > 0.0);
        let gate_freeze = count <= GATE_SLOT && (gate.connected || gate.capture_pending || held);
        let gate_recapture = core::mem::take(&mut gate.capture_pending);
        if gate_freeze {
            specs[GATE_SLOT] = ExpanderSpec::Freeze {
                active: gate.high || gate_recapture,
                drift: gate.drift,
            };
        }
        let need_b = core.sidechain_connected
            && specs
                .iter()
                .any(|s| matches!(s, ExpanderSpec::Cross { .. }));
        // Include every possible pass, even when an expander later takes a cheap
        // bypass branch. Each slice may leave fewer than MAX_UNIT_COST units
        // unused at a stage boundary, so reserve that much headroom per sample.
        let transforms = if need_b { 3 } else { 2 };
        let mut work = n * (if need_b { 2 } else { 1 })
            + transforms * (n / 2) * n.trailing_zeros() as usize
            + n / 2
            + n
            + n; // conjugate symmetry, inverse bit reversal, OLA
        for (slot, spec) in specs.into_iter().enumerate() {
            work += bins
                * match spec {
                    ExpanderSpec::Bypassed => 0,
                    ExpanderSpec::Freeze { .. } => if gate_freeze && slot == GATE_SLOT { 8 } else { 6 },
                    ExpanderSpec::Scramble { .. } => 12,
                    ExpanderSpec::Cross { .. } if need_b => 8,
                    ExpanderSpec::Cross { .. } => 0,
                    ExpanderSpec::Wipe { .. } => 3,
                    ExpanderSpec::Bridge { .. } => 3,
                    ExpanderSpec::Canvas { replace, .. } => if replace { 5 } else { 4 },
                };
        }
        self.job = SpectralJob {
            stage: Stage::Load,
            fft_len: 2,
            input_start: self.in_write,
            output_start: (self.ola_cursor + DEADLINE_SAMPLES) & (MAX_FFT_SIZE * 2 - 1),
            frame_index: self.frame_index,
            sample_rate,
            seed: core.seed % 1000,
            need_b,
            gate_freeze,
            gate_recapture,
            gate_release_ms: gate.release_ms,
            chain: specs,
            work_per_sample: work.div_ceil(DEADLINE_SAMPLES) + if gate_freeze { 8 } else { MAX_UNIT_COST },
            samples_left: DEADLINE_SAMPLES,
            ..SpectralJob::default()
        };
        // Invalidate ownership metadata only. Clearing a whole Freeze array here
        // would put another large burst on the frame boundary; capture overwrites
        // every used bin before it can be read.
        for (owner, state) in self.freeze_owners.iter_mut().zip(&mut self.freezes) {
            if owner.is_some_and(|slot| !matches!(specs[slot], ExpanderSpec::Freeze { .. })) {
                *owner = None;
                state.invalidate();
            }
        }
        for (slot, spec) in specs.iter().enumerate() {
            if matches!(spec, ExpanderSpec::Freeze { .. })
                && !self.freeze_owners.contains(&Some(slot))
            {
                if let Some(index) = self.freeze_owners.iter().position(Option::is_none) {
                    self.freeze_owners[index] = Some(slot);
                    self.freezes[index].invalidate();
                }
            }
            if !matches!(spec, ExpanderSpec::Bridge { .. }) {
                self.expanders[slot].bridge = BridgeState::default();
            }
        }
        self.bridge_deadline_left = DEADLINE_SAMPLES;
        self.next_bridge_word = self.last_bridge_word;
        self.next_bridge_present = false;
    }

    pub(super) fn process_spectral_slice(
        &mut self,
        live_chain: &[ExpanderSpec],
        canvas: Option<SpectralCanvasImage<'_>>,
    ) {
        self.job.last_slice_work = 0;
        if self.job.is_idle() {
            return;
        }
        let mut budget = self.job.work_per_sample;
        while budget > 0 && !self.job.is_idle() {
            let spent = self.advance_spectral_job(budget, live_chain, canvas);
            debug_assert!(spent <= budget);
            budget -= spent;
            self.job.last_slice_work += spent;
        }
        self.job.samples_left = self.job.samples_left.saturating_sub(1);
        debug_assert!(
            self.job.samples_left > 0 || self.job.is_idle(),
            "spectral work missed its deadline"
        );
    }

    fn move_stage(&mut self, stage: Stage) {
        self.job.stage = stage;
        self.job.cursor = 0;
        self.job.fft_len = 2;
    }

    fn advance_spectral_job(
        &mut self,
        budget: usize,
        live_chain: &[ExpanderSpec],
        canvas: Option<SpectralCanvasImage<'_>>,
    ) -> usize {
        let n = self.size.samples();
        let bins = self.size.bins();
        match self.job.stage {
            Stage::Idle => 0,
            Stage::Load => {
                let cost = if self.job.need_b { 2 } else { 1 };
                if budget < cost {
                    return budget;
                }
                let end = (self.job.cursor + budget / cost).min(n);
                let bits = n.trailing_zeros();
                // Always READ the ring oldest-first. The next incoming sample
                // overwrites its oldest slot; bit-reversed reads would lose it.
                for k in self.job.cursor..end {
                    let src = (self.job.input_start + k) & (n - 1);
                    let dst = k.reverse_bits() >> (usize::BITS - bits);
                    self.fft_re_a[dst] = self.in_ring_a[src] * self.window[k];
                    self.fft_im_a[dst] = 0.0;
                    if self.job.need_b {
                        self.fft_re_b[dst] = self.in_ring_b[src] * self.window[k];
                        self.fft_im_b[dst] = 0.0;
                    }
                }
                let spent = (end - self.job.cursor) * cost;
                self.job.cursor = end;
                if end == n {
                    self.move_stage(Stage::ForwardA);
                }
                spent
            }
            Stage::ForwardA | Stage::ForwardB | Stage::Inverse => {
                let inverse = self.job.stage == Stage::Inverse;
                let (re, im) = if self.job.stage == Stage::ForwardB {
                    (&mut self.fft_re_b, &mut self.fft_im_b)
                } else {
                    (&mut self.fft_re_a, &mut self.fft_im_a)
                };
                let half = self.job.fft_len / 2;
                let stride = MAX_FFT_SIZE / self.job.fft_len;
                let end = (self.job.cursor + budget).min(n / 2);
                for i in self.job.cursor..end {
                    let k = i & (half - 1);
                    let base = (i & !(half - 1)) * 2;
                    let u = base + k;
                    let v = u + half;
                    let [wr, wi] = FFT_TWIDDLES[k * stride];
                    let wi = if inverse { wi } else { -wi };
                    let vr = re[v] * wr - im[v] * wi;
                    let vi = re[v] * wi + im[v] * wr;
                    let ur = re[u];
                    let ui = im[u];
                    re[u] = ur + vr;
                    im[u] = ui + vi;
                    re[v] = ur - vr;
                    im[v] = ui - vi;
                }
                let spent = end - self.job.cursor;
                self.job.cursor = end;
                if end == n / 2 {
                    self.job.cursor = 0;
                    self.job.fft_len *= 2;
                    if self.job.fft_len > n {
                        self.move_stage(match self.job.stage {
                            Stage::ForwardA if self.job.need_b => Stage::ForwardB,
                            Stage::ForwardA | Stage::ForwardB => Stage::Expand,
                            _ => Stage::OverlapAdd,
                        });
                    }
                }
                spent
            }
            Stage::Expand => {
                if self.job.slot == MAX_ROW_EXPANDERS {
                    self.fft_im_a[0] = 0.0;
                    self.fft_im_a[n / 2] = 0.0;
                    self.move_stage(Stage::Mirror);
                    self.job.cursor = 1;
                    return 0;
                }
                self.advance_expander(budget, live_chain, canvas)
            }
            Stage::Mirror => {
                let end = (self.job.cursor + budget).min(bins - 1);
                for k in self.job.cursor..end {
                    self.fft_re_a[n - k] = self.fft_re_a[k];
                    self.fft_im_a[n - k] = -self.fft_im_a[k];
                }
                let spent = end - self.job.cursor;
                self.job.cursor = end;
                if end == bins - 1 {
                    self.move_stage(Stage::Reverse);
                }
                spent
            }
            Stage::Reverse => {
                let end = (self.job.cursor + budget).min(n);
                let bits = n.trailing_zeros();
                for k in self.job.cursor..end {
                    let j = k.reverse_bits() >> (usize::BITS - bits);
                    if k < j {
                        self.fft_re_a.swap(k, j);
                        self.fft_im_a.swap(k, j);
                    }
                }
                let spent = end - self.job.cursor;
                self.job.cursor = end;
                if end == n {
                    self.move_stage(Stage::Inverse);
                }
                spent
            }
            Stage::OverlapAdd => {
                let end = (self.job.cursor + budget).min(n);
                let inverse_n = 1.0 / n as f32;
                for k in self.job.cursor..end {
                    let dst = (self.job.output_start + k) & (MAX_FFT_SIZE * 2 - 1);
                    let w = self.window[k];
                    self.ola_sum[dst] += (self.fft_re_a[k] * inverse_n) * w;
                    self.ola_wsum[dst] += w * w;
                }
                let spent = end - self.job.cursor;
                self.job.cursor = end;
                if end == n {
                    self.move_stage(Stage::Idle);
                }
                spent
            }
        }
    }

    fn next_expander(&mut self) {
        self.job.slot += 1;
        self.job.phase = 0;
        self.job.cursor = 0;
    }

    fn next_phase(&mut self) {
        self.job.phase += 1;
        self.job.cursor = 0;
    }

    fn advance_expander(
        &mut self,
        budget: usize,
        live_chain: &[ExpanderSpec],
        canvas: Option<SpectralCanvasImage<'_>>,
    ) -> usize {
        let slot = self.job.slot;
        let bins = self.size.bins();
        match self.job.chain[slot] {
            ExpanderSpec::Bypassed => {
                self.next_expander();
                0
            }
            ExpanderSpec::Freeze { active, drift } => {
                let gate = self.job.gate_freeze && slot == GATE_SLOT;
                if self.job.cursor == 0 {
                    self.job.freeze_slot = self
                        .freeze_owners
                        .iter()
                        .position(|&owner| owner == Some(slot));
                    if let Some(index) = self.job.freeze_slot {
                        let state = &mut self.freezes[index];
                        if state.size_bins != bins {
                            state.invalidate();
                            state.size_bins = bins;
                        }
                        self.job.freeze_capture = active && (!state.was_active || (gate && self.job.gate_recapture));
                        // A static freeze at startup should latch audio instead of
                        // the leading zero-filled analysis window.
                        state.waiting_for_signal = self.job.freeze_capture
                            && !gate
                            && (!state.has_prev_live || state.waiting_for_signal)
                            && self.samples_since_signal < self.size.samples() / 2;
                        if active && !state.waiting_for_signal {
                            state.held_mix = 1.0;
                        } else {
                            let release = if gate { self.job.gate_release_ms } else { 0.0 };
                            let step = self.size.hop() as f32
                                / (self.job.sample_rate * release * 0.001).max(1.0);
                            state.held_mix = (state.held_mix - step).max(0.0);
                        }
                    }
                }
                let Some(index) = self.job.freeze_slot else {
                    self.next_expander();
                    return 0;
                };
                let cost = if gate { 8 } else { 6 };
                if budget < cost {
                    return budget;
                }
                let end = (self.job.cursor + budget / cost).min(bins);
                let state = &mut self.freezes[index];
                let drift = drift.clamp(0.0, 1.0) * 0.5;
                let expected = TAU * self.size.hop() as f32 / self.size.samples() as f32;
                for k in self.job.cursor..end {
                    let live_re = self.fft_re_a[k];
                    let live_im = self.fft_im_a[k];
                    if !active || state.waiting_for_signal {
                        state.prev_live_phase[k] = atan2_f32(live_im, live_re);
                    }
                    if state.held_mix == 0.0 {
                        continue;
                    }
                    if self.job.freeze_capture {
                        let re = self.fft_re_a[k];
                        let im = self.fft_im_a[k];
                        let phase = atan2_f32(im, re);
                        state.held_mag[k] = sqrt_f32(re * re + im * im);
                        state.running_phase[k] = phase;
                        let omega = expected * k as f32;
                        state.phase_advance[k] = if state.has_prev_live {
                            omega + wrap_rad(phase - state.prev_live_phase[k] - omega)
                        } else {
                            omega
                        };
                    } else {
                        let noise = if drift > 0.0 {
                            drift
                                * seeded_unit_bipolar(
                                    self.job.seed,
                                    self.job.frame_index,
                                    k,
                                    0x4652_5a31,
                                )
                        } else {
                            0.0
                        };
                        state.running_phase[k] =
                            wrap_rad(state.running_phase[k] + state.phase_advance[k] + noise);
                    }
                    let (s, c) = sin_cos_turns(state.running_phase[k] * (1.0 / TAU));
                    let endpoint = k == 0 || k + 1 == bins;
                    let held_re = if endpoint && !gate { state.held_mag[k] } else { state.held_mag[k] * c };
                    let held_im = if endpoint { 0.0 } else { state.held_mag[k] * s };
                    if state.held_mix == 1.0 {
                        self.fft_re_a[k] = held_re;
                        self.fft_im_a[k] = held_im;
                    } else {
                        self.fft_re_a[k] = live_re + (held_re - live_re) * state.held_mix;
                        self.fft_im_a[k] = live_im + (held_im - live_im) * state.held_mix;
                    }
                }
                let spent = (end - self.job.cursor) * cost;
                self.job.cursor = end;
                if end == bins {
                    state.was_active = active && !state.waiting_for_signal;
                    if !state.was_active {
                        state.has_prev_live = true;
                    }
                    self.next_expander();
                }
                spent
            }
            ExpanderSpec::Scramble {
                range_semitones,
                hold_frames,
                phase_diffuse,
            } => {
                let range = range_semitones.clamp(0.0, 12.0);
                let diffuse = phase_diffuse.clamp(0.0, 1.0);
                if range <= 1.0e-5 && diffuse <= 1.0e-5 {
                    self.next_expander();
                    return 0;
                }
                let cost = match self.job.phase {
                    0 => 3,
                    3 => 6,
                    _ => 1,
                };
                if budget < cost {
                    return budget;
                }
                let end = (self.job.cursor + budget / cost).min(bins);
                let hold = u64::from(hold_frames.clamp(1, 64));
                let epoch = self.job.frame_index / hold;
                let epoch_frame = (self.job.frame_index % hold) as f32;
                let hop_turn = self.size.hop() as f32 / self.size.samples() as f32;
                for i in self.job.cursor..end {
                    match self.job.phase {
                        0 => {
                            let re = self.fft_re_a[i];
                            let im = self.fft_im_a[i];
                            self.scratch_mag[i] = sqrt_f32(re * re + im * im);
                            // This buffer caches each peak's integer bin shift.
                            // Rotate the original complex sample directly below;
                            // a polar conversion and reconstruction are redundant.
                            self.scratch_phase[i] = f32::NAN;
                            self.scratch_out_re[i] = 0.0;
                            self.scratch_out_im[i] = 0.0;
                        }
                        1 => {
                            self.scratch_peak[i] =
                                left_peak(&self.scratch_mag[..bins], &self.scratch_peak[..bins], i);
                        }
                        2 => {
                            let k = bins - 1 - i;
                            // Match the original right-first, strict-inequality
                            // peak walk, including plateaus and spectral valleys.
                            self.scratch_peak[k] = right_first_peak(
                                &self.scratch_mag[..bins],
                                &self.scratch_peak[..bins],
                                k,
                            );
                        }
                        3 if i > 0 && i + 1 < bins => {
                            let peak = self.scratch_peak[i] as usize;
                            let cached = self.scratch_phase[peak];
                            let dk = if cached.is_nan() {
                                let r =
                                    seeded_unit_bipolar(self.job.seed, epoch, peak, 0x5343_524d);
                                let ratio = exp2_f32(r * range * (1.0 / 12.0));
                                let target = floor_f32(peak as f32 * ratio + 0.5) as isize;
                                let shift = target - peak as isize;
                                self.scratch_phase[peak] = shift as f32;
                                shift
                            } else {
                                cached as isize
                            };
                            let dst = i as isize + dk;
                            if dst > 0 && (dst as usize) < bins - 1 {
                                let dst = dst as usize;
                                let diffusion = if diffuse > 0.0 {
                                    0.5 * diffuse
                                        * seeded_unit_bipolar(
                                            self.job.seed,
                                            epoch,
                                            dst,
                                            0x5048_4446,
                                        )
                                } else {
                                    0.0
                                };
                                let turns = dk as f32 * hop_turn * epoch_frame + diffusion;
                                let (s, c) = sin_cos_turns(turns);
                                let re = self.fft_re_a[i];
                                let im = self.fft_im_a[i];
                                self.scratch_out_re[dst] += re * c - im * s;
                                self.scratch_out_im[dst] += re * s + im * c;
                            }
                        }
                        4 => {
                            if i == 0 || i + 1 == bins {
                                self.fft_re_a[i] = self.scratch_mag[i];
                                self.fft_im_a[i] = 0.0;
                            } else {
                                self.fft_re_a[i] = self.scratch_out_re[i];
                                self.fft_im_a[i] = self.scratch_out_im[i];
                            }
                        }
                        _ => {}
                    }
                }
                let spent = (end - self.job.cursor) * cost;
                self.job.cursor = end;
                if end == bins {
                    if self.job.phase == 4 {
                        self.next_expander();
                    } else {
                        self.next_phase();
                    }
                }
                spent
            }
            ExpanderSpec::Cross {
                mode,
                depth,
                smooth,
            } => {
                let depth = depth.clamp(0.0, 1.0);
                if !self.job.need_b || depth <= 0.0 {
                    self.next_expander();
                    return 0;
                }
                if self.job.phase == 0 && self.job.cursor == 0 {
                    self.job.accum = 0.0;
                    self.job.maximum = 0.0;
                    self.job.power_in = 0.0;
                    self.job.power_out = 0.0;
                }
                let cost = match self.job.phase {
                    0 => 2,
                    2 => 4,
                    _ => 1,
                };
                if budget < cost {
                    return budget;
                }
                let end = (self.job.cursor + budget / cost).min(bins);
                let radius = (smooth.clamp(0.0, 1.0) * 127.0) as usize;
                for k in self.job.cursor..end {
                    match self.job.phase {
                        0 => {
                            let re = self.fft_re_b[k];
                            let im = self.fft_im_b[k];
                            self.job.accum += sqrt_f32(re * re + im * im);
                            self.scratch_phase[k] = self.job.accum;
                        }
                        1 => {
                            let lo = k.saturating_sub(radius);
                            let hi = (k + radius).min(bins - 1);
                            let sum = self.scratch_phase[hi]
                                - if lo > 0 {
                                    self.scratch_phase[lo - 1]
                                } else {
                                    0.0
                                };
                            let envelope = sum / (hi - lo + 1) as f32;
                            self.scratch_mag[k] = envelope;
                            self.job.maximum = self.job.maximum.max(envelope);
                        }
                        2 => match mode {
                            CrossMode::Multiply => {
                                if self.job.maximum <= 1.0e-12 {
                                    self.fft_re_a[k] = 0.0;
                                    self.fft_im_a[k] = 0.0;
                                } else {
                                    let weight = if k == 0 || k + 1 == bins { 1.0 } else { 2.0 };
                                    let re = self.fft_re_a[k];
                                    let im = self.fft_im_a[k];
                                    self.job.power_in += weight * (re * re + im * im);
                                    let gain = powf_pos(
                                        self.scratch_mag[k] * (1.0 / self.job.maximum),
                                        depth,
                                    );
                                    self.fft_re_a[k] *= gain;
                                    self.fft_im_a[k] *= gain;
                                    let re = self.fft_re_a[k];
                                    let im = self.fft_im_a[k];
                                    self.job.power_out += weight * (re * re + im * im);
                                }
                            }
                            CrossMode::Morph => {
                                let re = self.fft_re_a[k];
                                let im = self.fft_im_a[k];
                                let ma = sqrt_f32(re * re + im * im);
                                let mb = self.scratch_mag[k];
                                let scale = if ma <= 1.0e-15 {
                                    0.0
                                } else if mb <= 1.0e-15 {
                                    exp2_f32(-46.5 * depth)
                                } else {
                                    powf_pos(ma, 1.0 - depth) * powf_pos(mb, depth) / ma
                                };
                                self.fft_re_a[k] *= scale;
                                self.fft_im_a[k] *= scale;
                            }
                        },
                        _ => {
                            self.fft_re_a[k] *= self.job.gain;
                            self.fft_im_a[k] *= self.job.gain;
                        }
                    }
                }
                let spent = (end - self.job.cursor) * cost;
                self.job.cursor = end;
                if end == bins {
                    if self.job.phase == 3 || (self.job.phase == 2 && mode == CrossMode::Morph) {
                        self.next_expander();
                    } else if self.job.phase == 2 {
                        if self.job.power_out > 1.0e-18 && self.job.power_in > 0.0 {
                            self.job.gain =
                                sqrt_f32(self.job.power_in / self.job.power_out).min(15.848_932);
                            self.next_phase();
                        } else {
                            self.next_expander();
                        }
                    } else {
                        self.next_phase();
                    }
                }
                spent
            }
            ExpanderSpec::Wipe { wipe, soft } => {
                let wipe = wipe.clamp(-1.0, 1.0);
                if wipe.abs() <= 1.0e-5 {
                    self.next_expander();
                    return 0;
                }
                const COST: usize = 3;
                if budget < COST {
                    return budget;
                }
                let end = (self.job.cursor + budget / COST).min(bins);
                let f_min = self.job.sample_rate / self.size.samples() as f32;
                let f_max = 0.5 * self.job.sample_rate;
                let span = log2_f32(f_max / f_min).max(1.0);
                let width = 2.0 * soft.clamp(0.0, 1.0);
                let edge = if wipe > 0.0 {
                    wipe * span
                } else {
                    (1.0 + wipe) * span
                };
                for k in self.job.cursor..end {
                    let hz = if k == 0 {
                        0.25 * f_min
                    } else {
                        k as f32 * f_min
                    };
                    let pos = log2_f32(hz / f_min);
                    let gain = if width <= 1.0e-4 {
                        if (wipe > 0.0 && pos < edge) || (wipe < 0.0 && pos > edge) {
                            0.0
                        } else {
                            1.0
                        }
                    } else {
                        let t = if wipe > 0.0 {
                            (pos - (edge - 0.5 * width)) / width
                        } else {
                            ((edge + 0.5 * width) - pos) / width
                        }
                        .clamp(0.0, 1.0);
                        t * t * (3.0 - 2.0 * t)
                    };
                    self.fft_re_a[k] *= gain;
                    self.fft_im_a[k] *= gain;
                }
                let spent = (end - self.job.cursor) * COST;
                self.job.cursor = end;
                if end == bins {
                    self.next_expander();
                }
                spent
            }
            ExpanderSpec::Bridge {
                thresh_dbfs,
                hyst_db,
                slew_ms,
                ..
            } => {
                if self.job.phase == 0 && self.job.cursor == 0 {
                    self.job.band_power = [0.0; 8];
                    self.job.band_counts = [0; 8];
                    // MASK is an event input: sample it when this Bridge receives
                    // its frame, once, rather than again for each processing slice.
                    self.job.mask = match live_chain.get(slot) {
                        Some(ExpanderSpec::Bridge { mask_in, .. }) => *mask_in,
                        _ => None,
                    };
                    let state = &mut self.expanders[slot].bridge;
                    if state.size_bins != bins
                        || (state.sample_rate - self.job.sample_rate).abs() > 0.5
                    {
                        *state = BridgeState {
                            size_bins: bins,
                            sample_rate: self.job.sample_rate,
                            ..BridgeState::default()
                        };
                    }
                }
                let cost = if self.job.phase == 0 { 2 } else { 1 };
                if budget < cost {
                    return budget;
                }
                let end = (self.job.cursor + budget / cost).min(bins);
                let bin_hz = self.job.sample_rate / self.size.samples() as f32;
                for k in self.job.cursor..end {
                    let band = bridge_band(k, bin_hz);
                    if self.job.phase == 0 {
                        self.job.band_counts[band] += 1;
                        let re = self.fft_re_a[k];
                        let im = self.fft_im_a[k];
                        let mag2 = re * re + im * im;
                        if mag2.is_finite() {
                            self.job.band_power[band] += if k == 0 || k + 1 == bins {
                                mag2
                            } else {
                                2.0 * mag2
                            };
                        }
                    } else {
                        let gain = self.expanders[slot].bridge.gains[band];
                        self.fft_re_a[k] *= gain;
                        self.fft_im_a[k] *= gain;
                    }
                }
                let spent = (end - self.job.cursor) * cost;
                self.job.cursor = end;
                if end == bins {
                    if self.job.phase == 0 {
                        self.finish_bridge_detection(thresh_dbfs, hyst_db, slew_ms);
                        self.next_phase();
                    } else {
                        self.next_expander();
                    }
                }
                spent
            }
            ExpanderSpec::Canvas { active, replace, beat } => {
                if !active {
                    self.next_expander();
                    return 0;
                }
                let Some(image) = canvas else {
                    self.next_expander();
                    return 0;
                };
                let cost = if replace { 5 } else { 4 };
                if budget < cost {
                    return budget;
                }
                let end = (self.job.cursor + budget / cost).min(bins);
                let column = image.playback_column(beat);
                let bin_hz = self.job.sample_rate / self.size.samples() as f32;
                let mag_full = crate::spectral_canvas::canvas_mag_full(self.size.samples());
                for k in self.job.cursor..end {
                    let band = image.band_index_for_hz(k as f32 * bin_hz);
                    let painted = image.cell(band, column);
                    let re = self.fft_re_a[k];
                    let im = self.fft_im_a[k];
                    if replace {
                        let live_mag = sqrt_f32(re * re + im * im);
                        // Keep the live phase above the noise floor; below it a
                        // phase estimate is meaningless, so emit at phase zero.
                        if live_mag > mag_full * 1.0e-6 {
                            let scale = (painted * mag_full) / live_mag;
                            self.fft_re_a[k] = re * scale;
                            self.fft_im_a[k] = im * scale;
                        } else {
                            self.fft_re_a[k] = painted * mag_full;
                            self.fft_im_a[k] = 0.0;
                        }
                    } else {
                        self.fft_re_a[k] = re * painted;
                        self.fft_im_a[k] = im * painted;
                    }
                }
                let spent = (end - self.job.cursor) * cost;
                self.job.cursor = end;
                if end == bins {
                    self.next_expander();
                }
                spent
            }
        }
    }

    fn finish_bridge_detection(&mut self, thresh_dbfs: f32, hyst_db: f32, slew_ms: f32) {
        let n = self.size.samples() as f32;
        let norm = n * n * 0.375;
        let threshold = thresh_dbfs.clamp(-72.0, 0.0);
        let hyst = hyst_db.clamp(0.0, 24.0);
        let on = exp2_f32(threshold * (1.0 / 6.020_599_9));
        let off = exp2_f32((threshold - hyst) * (1.0 / 6.020_599_9));
        let tau = slew_ms.clamp(0.0, 250.0) * 0.001;
        let alpha = if tau <= 1.0e-6 {
            1.0
        } else {
            (1.0 - exp_f32(-(self.size.hop() as f32) / (self.job.sample_rate * tau)))
                .clamp(0.0, 1.0)
        };
        let state = &mut self.expanders[self.job.slot].bridge;
        let mask = self.job.mask.unwrap_or(0xff);
        let mut activity = 0u8;
        for band in 0..8 {
            if self.job.band_counts[band] != 0 && self.job.band_power[band] > 0.0 {
                let rms = sqrt_f32(self.job.band_power[band] / norm);
                let was_on = (state.activity >> band) & 1 != 0;
                if if hyst <= 1.0e-5 || !was_on {
                    rms >= on
                } else {
                    rms > off
                } {
                    activity |= 1 << band;
                }
            }
            let target = if (mask >> band) & 1 != 0 { 1.0 } else { 0.0 };
            let gain = state.gains[band] + (target - state.gains[band]) * alpha;
            state.gains[band] = if (target - gain).abs() < 1.0e-6 {
                target
            } else {
                gain
            };
        }
        state.activity = activity;
        self.next_bridge_word = activity;
        self.next_bridge_present = true;
    }
}

#[inline]
fn left_peak(magnitude: &[f32], peaks: &[u16], bin: usize) -> u16 {
    if bin > 1 && bin + 1 < magnitude.len() && magnitude[bin - 1] > magnitude[bin] {
        peaks[bin - 1]
    } else {
        bin as u16
    }
}

#[inline]
fn right_first_peak(magnitude: &[f32], peaks: &[u16], bin: usize) -> u16 {
    if bin > 0 && bin + 1 < magnitude.len() - 1 && magnitude[bin + 1] > magnitude[bin] {
        peaks[bin + 1]
    } else {
        peaks[bin]
    }
}

fn bridge_band(bin: usize, bin_hz: f32) -> usize {
    const EDGES: [f32; 7] = [125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
    let hz = bin as f32 * bin_hz;
    let mut band = 0;
    while band < EDGES.len() && hz >= EDGES[band] {
        band += 1;
    }
    band
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_twiddles_match_former_per_row_cache_for_every_fft_stage() {
        for size in FftSize::ALL {
            let n = size.samples();
            let mut fft_len = 2;
            while fft_len <= n {
                for k in 0..fft_len / 2 {
                    let former_index = k * (n / fft_len);
                    let turns = core::hint::black_box(former_index as f32 / n as f32);
                    let (sin, cos) = sin_cos_turns(turns);
                    let [actual_cos, actual_sin] = FFT_TWIDDLES[k * (MAX_FFT_SIZE / fft_len)];
                    assert_eq!(
                        actual_cos.to_bits(),
                        cos.to_bits(),
                        "{size:?} len={fft_len} k={k}"
                    );
                    assert_eq!(
                        actual_sin.to_bits(),
                        sin.to_bits(),
                        "{size:?} len={fft_len} k={k}"
                    );
                }
                fft_len *= 2;
            }
        }
    }

    fn compare_peak_maps(magnitude: &[f32]) {
        let mut peaks = [0u16; MAX_BINS];
        for bin in 0..magnitude.len() {
            peaks[bin] = left_peak(magnitude, &peaks, bin);
        }
        for bin in (0..magnitude.len()).rev() {
            peaks[bin] = right_first_peak(magnitude, &peaks, bin);
        }
        for bin in 1..magnitude.len() - 1 {
            // Independent slow reference: the original right-first peak walk.
            let mut peak = bin;
            while peak + 1 < magnitude.len() - 1 && magnitude[peak + 1] > magnitude[peak] {
                peak += 1;
            }
            while peak > 1 && magnitude[peak - 1] > magnitude[peak] {
                peak -= 1;
            }
            assert_eq!(
                peaks[bin] as usize, peak,
                "bin={bin}, magnitude={magnitude:?}"
            );
        }
    }

    #[test]
    fn linear_peak_map_matches_original_walk_for_plateaus_valleys_and_long_slopes() {
        // Exhaust the short spectra, including ties and valleys that choose a
        // right-hand peak even when a higher peak is available to their left.
        let mut short = [0.0; 8];
        for mut pattern in 0..3usize.pow(short.len() as u32) {
            for magnitude in &mut short {
                *magnitude = (pattern % 3) as f32;
                pattern /= 3;
            }
            compare_peak_maps(&short);
        }
        let mut long = [0.0; MAX_BINS];
        for kind in 0..5 {
            for (bin, magnitude) in long.iter_mut().enumerate() {
                *magnitude = match kind {
                    0 => bin as f32,
                    1 => (MAX_BINS - bin) as f32,
                    2 => bin.abs_diff(MAX_BINS / 2) as f32,
                    3 => ((bin / 31) % 7) as f32,
                    _ => 0.0,
                };
            }
            compare_peak_maps(&long);
        }
    }
}
