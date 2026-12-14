// SPDX-License-Identifier: BSD-3-Clause
//! Uniform partitioned stereo FIR. Storage and prepared responses belong to the
//! host. Only the first partition runs at the block boundary. The older input
//! spectra are already available, so distribute their products over the block.

pub const BLOCK: usize = 512;
pub const SIZE: usize = BLOCK * 2;
pub const BINS: usize = BLOCK + 1;
pub type Frame = [f32; 2];
/// Stereo real components followed by stereo imaginary components.
pub type Bin = [f32; 4];

pub trait Host {
    fn process(&self, input: Frame, epoch: u64) -> Frame;
}

pub fn transform(data: &mut [Bin], roots: &[Frame], inverse: bool) {
    debug_assert_eq!(data.len(), SIZE);
    for i in 0..SIZE {
        let j = i.reverse_bits() >> (usize::BITS - SIZE.ilog2());
        if j > i { data.swap(i, j); }
    }
    let mut half = 1;
    while half < SIZE {
        let stride = BLOCK / half;
        for chunk in data.chunks_exact_mut(2 * half) {
            let (a, b) = chunk.split_at_mut(half);
            for (k, (x, y)) in a.iter_mut().zip(b).enumerate() {
                let [cos, sin] = roots[k * stride];
                let sin = if inverse { sin } else { -sin };
                for c in 0..2 {
                    let re = cos * y[c] - sin * y[c + 2];
                    let im = cos * y[c + 2] + sin * y[c];
                    y[c] = x[c] - re;
                    y[c + 2] = x[c + 2] - im;
                    x[c] += re;
                    x[c + 2] += im;
                }
            }
        }
        half *= 2;
    }
}

fn accumulate(sum: &mut [Bin], input: &[Bin], response: &[Bin]) {
    for ((s, x), h) in sum.iter_mut().zip(input).zip(response) {
        for c in 0..2 {
            s[c] += x[c] * h[c] - x[c + 2] * h[c + 2];
            s[c + 2] += x[c] * h[c + 2] + x[c + 2] * h[c];
        }
    }
}

#[derive(Default)]
pub struct Cursor {
    pos: usize,
    head: usize,
    valid: usize,
    silent: usize,
    epoch: u64,
}

/// Scratch holds two transforms. Output holds a block plus overlap.
/// History must hold at least as many bins as the prepared impulse.
pub struct Buffers<'a> {
    pub scratch: &'a mut [Bin],
    pub output: &'a mut [Frame],
    pub history: &'a mut [Bin],
}

impl Cursor {
    pub fn step(&mut self, input: Frame, epoch: u64, response: &[Bin], roots: &[Frame],
        buffers: Buffers<'_>) -> Frame {
        let parts = response.len() / BINS;
        if parts == 0 || response.len() > buffers.history.len() { return [0.; 2]; }
        if self.epoch != epoch { *self = Self { epoch, ..Self::default() }; }
        // An unused send or exhausted tail costs no FFT work. Do not read
        // old history after waking. The full block of latency is preserved.
        let input = input.map(|v| if v.is_finite() && v.abs() > 1e-24 { v } else { 0. });
        if input == [0.; 2] {
            if self.valid == 0 && self.pos == 0 { return [0.; 2]; }
            self.silent += 1;
            if self.silent > (parts + 2) * BLOCK {
                *self = Self { epoch, ..Self::default() };
                return [0.; 2];
            }
        } else {
            self.silent = 0;
        }
        let (block, sum) = buffers.scratch.split_at_mut(SIZE);
        let out = buffers.output;
        let history = buffers.history;
        let pos = self.pos;
        let wet = if self.valid == 0 { [0.; 2] } else { out[pos] };
        block[pos] = [input[0], input[1], 0., 0.];
        if pos == 0 { sum[..BINS].fill([0.; 4]); }
        let tails = self.valid.min(parts - 1);
        for i in pos * tails / BLOCK..(pos + 1) * tails / BLOCK {
            let prev = (self.head + parts - 1 - i) % parts;
            accumulate(&mut sum[..BINS], &history[prev * BINS..], &response[(i + 1) * BINS..]);
        }
        self.pos += 1;
        if self.pos == BLOCK {
            block[BLOCK..].fill([0.; 4]);
            transform(block, roots, false);
            history[self.head * BINS..][..BINS].copy_from_slice(&block[..BINS]);
            accumulate(&mut sum[..BINS], block, response);
            for k in 1..BLOCK {
                let [a,b,c,d] = sum[k];
                sum[SIZE - k] = [a,b,-c,-d];
            }
            transform(sum, roots, true);
            for i in 0..BLOCK {
                for c in 0..2 {
                    let tail = if self.valid == 0 { 0. } else { out[i + BLOCK][c] };
                    out[i][c] = sum[i][c] / SIZE as f32 + tail;
                    out[i + BLOCK][c] = sum[i + BLOCK][c] / SIZE as f32;
                }
            }
            self.valid = (self.valid + 1).min(parts);
            self.head = (self.head + 1) % parts;
            self.pos = 0;
        }
        wet
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec;

    #[test]
    fn streaming_matches_direct_fir_across_partition_wraps_and_reset() {
        let roots: std::vec::Vec<_> = (0..BLOCK).map(|i| {
            let t = core::f32::consts::TAU * i as f32 / SIZE as f32;
            [t.cos(), t.sin()]
        }).collect();
        let taps = [(0, [0.9, -0.2]), (511, [0.4, 0.1]), (512, [0.2, 0.5]),
            (777, [-0.1, -0.7]), (1539, [0.1, 0.4])];
        let mut ir = vec![[0.; 4]; 4 * BINS];
        let mut scratch = vec![[0.; 4]; SIZE * 2];
        for part in 0..4 {
            let block = &mut scratch[..SIZE];
            block.fill([0.; 4]);
            for (t, pair) in taps {
                if t / BLOCK == part {
                    block[t % BLOCK][..2].copy_from_slice(&pair);
                }
            }
            transform(block, &roots, false);
            ir[part * BINS..][..BINS].copy_from_slice(&block[..BINS]);
        }
        let mut c = Cursor::default();
        let mut history = vec![[0.; 4]; ir.len()];
        let mut output = vec![[0.; 2]; SIZE];
        let input = |n: usize| [(n % 17) as f32 / 17., (n % 29) as f32 / 29.];
        for n in 0..12000 {
            let reset = n >= 8111;
            let x = if reset { [0.; 2] } else { input(n) };
            let actual = c.step(x, reset as u64, &ir, &roots, Buffers {
                scratch: &mut scratch, output: &mut output, history: &mut history,
            });
            let mut reference = [0.; 2];
            if !reset {
                for (lag, gain) in taps {
                    if n >= BLOCK + lag {
                        let delayed = input(n - BLOCK - lag);
                        for ch in 0..2 { reference[ch] += delayed[ch] * gain[ch]; }
                    }
                }
            }
            for ch in 0..2 { assert!((actual[ch] - reference[ch]).abs() < 2e-6, "{n} {ch}"); }
        }
    }
}
