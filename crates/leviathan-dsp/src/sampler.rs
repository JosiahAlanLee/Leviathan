use leviathan_core::SoundLock;

use crate::lane_knobs::{LoopMode, SamplerKnobs};
use crate::{fast_sin_turns, lock_param};

pub const ROM_WAVE_LEN: usize = 1024;
pub const MAX_WAVE_LEN: usize = 8192;
pub const NUM_BANKS: usize = 4;
pub const EXTENDED_BANKS: usize = 16;
pub const EXTENDED_FRAMES: usize = 131_072;
pub const C4_HZ: f32 = 261.625_58;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleLoopMode {
    OneShot,
    ForwardLoop,
    PingPongLoop,
}

impl SampleLoopMode {
    #[inline]
    pub fn from_norm(v: f32) -> Self {
        if v < 0.33 {
            Self::OneShot
        } else if v < 0.66 {
            Self::ForwardLoop
        } else {
            Self::PingPongLoop
        }
    }
}

pub use leviathan_core::rack_routing::SampleRegion;

#[derive(Clone, Copy)]
pub struct ExtendedSample<'a> {
    pub pcm: &'a [i16],
    pub c4_rate: f32,
    pub region: SampleRegion,
}

pub trait ExtendedMemory {
    fn bank(&self, bank: usize) -> Option<ExtendedSample<'_>>;

    fn bank_count(&self) -> usize { EXTENDED_BANKS }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SamplerWindow {
    #[default]
    Off,
    Trim,
    Slices4,
    Slices8,
    Slices16,
}

impl SamplerWindow {
    pub fn range(self, len: usize, start: f32, end: f32) -> core::ops::Range<usize> {
        let fraction = |value: f32| value.clamp(0.0, 1.0);
        let slices = match self {
            Self::Off => return 0..len,
            Self::Trim => {
                let first = ((fraction(start) * len as f32) as usize).min(len - 1);
                let last = ((fraction(end) * len as f32) as usize).clamp(first + 1, len);
                return first..last;
            }
            Self::Slices4 => 4,
            Self::Slices8 => 8,
            Self::Slices16 => 16,
        };
        let slice = ((fraction(start) * slices as f32) as usize).min(slices - 1);
        let first = slice * len / slices;
        let last = ((slice + 1) * len / slices).max(first + 1);
        first..last
    }
}

/// Resolve the normalized sampler bank macro against the active sample memory.
pub fn window_bank(lock: &SoundLock, bank_count: usize) -> usize {
    (lock_param(lock, 3, 0.5).clamp(0.0, 0.999) * bank_count as f32) as usize
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ExtendedVoice {
    position: f64,
    finished: bool,
    gain: f32,
    window: core::ops::Range<usize>,
    reverse: bool,
    env: f32,
    scan_phase: f32,
    hold_phase: f32,
    held: f32,
}

/// The Off window from LpStart (where playback begins) and LpWindow (how much
/// of the rest plays); the whole sample at their defaults.
fn off_window(len: usize, start: f32, window: f32) -> core::ops::Range<usize> {
    let first = ((start.clamp(0.0, 0.8) * len as f32) as usize).min(len.saturating_sub(1));
    let rest = len - first;
    let span = if window >= 0.85 {
        rest
    } else {
        ((window.max(0.0) / 0.85 * rest as f32) as usize).clamp(32.min(rest), rest)
    };
    first..first + span
}

impl ExtendedVoice {
    pub(crate) fn step(
        &mut self,
        memory: &dyn ExtendedMemory,
        pitch: f32,
        rate: f32,
        lock: &SoundLock,
        own: &SoundLock,
        attack: Option<f32>,
        gate: bool,
        mode: SamplerWindow,
    ) -> f32 {
        let bank = window_bank(lock, memory.bank_count());
        let Some(sample) = memory.bank(bank) else { return 0.0 };
        let bank_pcm = &sample.pcm[sample.region.frames(sample.pcm.len())];
        let knobs = SamplerKnobs::from_lock(own, rate);
        if let Some(gain) = attack {
            self.position = 0.0;
            self.finished = false;
            self.reverse = false;
            self.gain = gain;
            self.env = 1.0;
            self.scan_phase = 0.0;
            self.hold_phase = 1.0;
            self.window = if mode == SamplerWindow::Off {
                off_window(bank_pcm.len(), lock_param(own, 4, 0.0), lock_param(own, 5, 0.85))
            } else {
                mode.range(bank_pcm.len(), lock_param(lock, 4, 0.0), lock_param(lock, 5, 0.85))
            };
        }
        if self.finished || self.window.is_empty() || self.window.end > bank_pcm.len() {
            return 0.0;
        }
        let pcm = &bank_pcm[self.window.clone()];
        let whole = mode == SamplerWindow::Off && self.window.len() == bank_pcm.len();
        let looping = gate && match knobs.loop_mode {
            LoopMode::OneShot => false,
            LoopMode::Region => mode == SamplerWindow::Off && sample.region.loop_enabled,
            LoopMode::Forward | LoopMode::PingPong => true,
        };
        let ping_pong = looping && knobs.loop_mode == LoopMode::PingPong;
        let last = (pcm.len() - 1) as f64;
        let advance = f64::from(sample.c4_rate) * f64::from(pitch / C4_HZ) / f64::from(rate);
        let read = match knobs.scan {
            None => self.position,
            Some((depth, hz)) => {
                self.scan_phase = (self.scan_phase + hz / rate) % 1.0;
                let wobble = f64::from(depth * fast_sin_turns(self.scan_phase)) * advance * f64::from(rate);
                (self.position + wobble).clamp(0.0, last)
            }
        };
        // A switch from forward looping can leave a fractional position beyond
        // the last real frame. Ping-pong never interpolates across the wrap seam.
        let read = if ping_pong { read.min(last) } else { read };
        let index = read as usize;
        let next = if index + 1 < pcm.len() { pcm[index + 1] }
            else if ping_pong { pcm[index] }
            else if looping { pcm[0] }
            else if whole { 0 } else { pcm[index] };
        let first = f32::from(pcm[index]);
        let fraction = (read - index as f64) as f32;
        let gain = if whole {
            self.gain
        } else {
            let fade_frames = 0.002 * f64::from(rate) * advance;
            let remaining = pcm.len() as f64 - self.position;
            self.gain * (self.position.min(remaining) / fade_frames).clamp(0.0, 1.0) as f32
        };
        let len = pcm.len() as f64;
        if ping_pong {
            // Traverse the real endpoints 0..=last in both directions, without
            // repeating either endpoint. Fold overshoots across as many turns
            // as needed, even when one advance spans the entire window.
            if last == 0.0 {
                self.position = 0.0;
                self.reverse = false;
            } else {
                let period = 2.0 * last;
                let position = self.position.min(last);
                let phase = (if self.reverse { period - position } else { position }) + advance;
                let phase = if phase >= period { phase % period } else { phase };
                self.reverse = phase >= last;
                self.position = if self.reverse { period - phase } else { phase };
            }
        } else if self.reverse {
            self.position -= advance;
            if self.position < 0.0 {
                if looping {
                    self.reverse = false;
                    self.position = (-self.position).min(len - 1.0);
                } else {
                    self.finished = true;
                }
            }
        } else {
            self.position += advance;
            if self.position >= len {
                if looping {
                    self.position %= len;
                } else {
                    self.finished = true;
                }
            }
        }
        let out = (first + (f32::from(next) - first) * fraction) * (gain * self.env / 32_768.0);
        self.env *= knobs.decay;
        match knobs.hold_hz {
            None => out,
            Some(hz) => {
                self.hold_phase += hz / rate;
                if self.hold_phase >= 1.0 {
                    self.hold_phase %= 1.0;
                    self.held = out;
                }
                self.held
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct SampleBank {
    pub waves: [[i16; MAX_WAVE_LEN]; NUM_BANKS],
    pub lengths: [usize; NUM_BANKS],
    pub c4_rates: [f32; NUM_BANKS],
    pub regions: [SampleRegion; NUM_BANKS],
}

impl Default for SampleBank {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtendedMemory for SampleBank {
    fn bank(&self, bank: usize) -> Option<ExtendedSample<'_>> {
        let len = *self.lengths.get(bank)?;
        Some(ExtendedSample { pcm: &self.waves[bank][..len], c4_rate: self.c4_rates[bank], region: self.regions[bank] })
    }
    fn bank_count(&self) -> usize { NUM_BANKS }
}

impl SampleBank {
    pub fn new() -> Self {
        let mut bank = core::mem::MaybeUninit::uninit();
        Self::init(&mut bank);
        // SAFETY: init has initialized the entire bank.
        unsafe { bank.assume_init() }
    }

    /// Build the ROM bank in caller-owned storage.
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        let bank = init_fields!(slot, Self {
            waves => |slot| crate::init::copy(slot, &[[0i16; MAX_WAVE_LEN]; NUM_BANKS]),
            lengths: [ROM_WAVE_LEN; NUM_BANKS],
            c4_rates: [C4_HZ * 128.0; NUM_BANKS],
            regions: [SampleRegion::default(); NUM_BANKS],
        });
        for b in 0..NUM_BANKS {
            bank.reset_rom_bank(b);
        }
        bank
    }

    /// Copy another bank into this one without building a bank on the stack.
    pub fn copy_from(&mut self, source: &Self) {
        // Naming every field makes a new one a compile error here.
        let Self { waves, lengths, c4_rates, regions } = source;
        self.waves.copy_from_slice(waves);
        self.lengths = *lengths;
        self.c4_rates = *c4_rates;
        self.regions = *regions;
    }

    pub fn reset_rom_bank(&mut self, bank_idx: usize) {
        if bank_idx >= NUM_BANKS {
            return;
        }
        self.lengths[bank_idx] = ROM_WAVE_LEN;
        self.c4_rates[bank_idx] = C4_HZ * 128.0;
        let wave = &mut self.waves[bank_idx];
        wave.fill(0);

        match bank_idx {
            0 => {
                for (i, slot) in wave[..ROM_WAVE_LEN].iter_mut().enumerate() {
                    let t = i as f32 / ROM_WAVE_LEN as f32;
                    let env = 1.0 - 0.75 * t;
                    let s = 0.50 * fast_sin_turns(t * 4.0)
                        + 0.32 * fast_sin_turns(t * 10.928)
                        + 0.18 * fast_sin_turns(t * 20.68);
                    *slot = ((s * env).clamp(-1.0, 1.0) * 30_000.0) as i16;
                }
            }
            1 => {
                for (i, slot) in wave[..ROM_WAVE_LEN].iter_mut().enumerate() {
                    let t = (i as f32 * 8.0) / ROM_WAVE_LEN as f32;
                    let cyc = t - (t as i32 as f32);
                    let pulse = if cyc < 0.32 { 0.75 } else { -0.45 };
                    let formant = 0.35 * fast_sin_turns(t * 3.0) + 0.20 * fast_sin_turns(t * 5.0);
                    let stepped =
                        (((pulse + formant).clamp(-1.0, 1.0) * 128.0) as i32 as f32) / 128.0;
                    *slot = (stepped * 29_000.0) as i16;
                }
            }
            2 => {
                for (i, slot) in wave[..ROM_WAVE_LEN].iter_mut().enumerate() {
                    let t = (i as f32 * 8.0) / ROM_WAVE_LEN as f32;
                    let chord = 0.34 * fast_sin_turns(t)
                        + 0.24 * fast_sin_turns(t * 1.189_207)
                        + 0.24 * fast_sin_turns(t * 1.498_307)
                        + 0.18 * fast_sin_turns(t * 1.781_797);
                    *slot = (chord.clamp(-1.0, 1.0) * 30_000.0) as i16;
                }
            }
            _ => {
                let mut rng: u32 = 0x517c_c1b7;
                for (i, slot) in wave[..ROM_WAVE_LEN].iter_mut().enumerate() {
                    let t = i as f32 / ROM_WAVE_LEN as f32;
                    rng ^= rng << 13;
                    rng ^= rng >> 17;
                    rng ^= rng << 5;
                    let noise = (rng as i32 as f32) * (1.0 / 2_147_483_648.0);
                    let body = fast_sin_turns(t * (14.0 - 6.0 * t)) * (1.0 - t);
                    let mix = (0.62 * body + 0.38 * noise * (1.0 - 0.65 * t)).clamp(-1.0, 1.0);
                    *slot = (mix * 30_500.0) as i16;
                }
            }
        }
    }

    pub fn load_pcm_with_rate(&mut self, bank: usize, samples: &[i16], c4_rate_hz: f32) {
        if bank >= NUM_BANKS || samples.is_empty() {
            return;
        }
        let len = samples.len().min(MAX_WAVE_LEN);
        self.waves[bank][..len].copy_from_slice(&samples[..len]);
        if len < MAX_WAVE_LEN {
            self.waves[bank][len..].fill(0);
        }
        self.lengths[bank] = len;
        self.c4_rates[bank] = c4_rate_hz.clamp(500.0, 192_000.0);
    }

    pub fn load_pcm(&mut self, bank: usize, samples: &[i16]) {
        self.load_pcm_with_rate(bank, samples, 48_000.0);
    }

    pub fn set_region(&mut self, bank: usize, region: SampleRegion) {
        if bank < NUM_BANKS && region.is_valid() {
            self.regions[bank] = region;
        }
    }
}

fn selected_bank(lock: &SoundLock) -> usize {
    (lock_param(lock, 3, 0.5).clamp(0.0, 0.999) * NUM_BANKS as f32) as usize
}

#[derive(Clone, Debug, Default)]
pub struct VarClockSamplerVoice {
    pos_q16: u32,
    dac_phase: f32,
    scan_phase: f32,
    reverse: bool,
    halted: bool,
    first_tick: bool,
    held_dac_sample: f32,
}

impl VarClockSamplerVoice {
    pub fn trigger(&mut self, bank: &SampleBank, lock: &SoundLock) {
        let bank_idx = selected_bank(lock);
        let active_len = bank.lengths[bank_idx].clamp(2, MAX_WAVE_LEN);
        let region = bank.regions[bank_idx];
        let trim = region.frames(active_len);
        let offset = if region.loop_enabled {
            0
        } else {
            (lock_param(lock, 4, 0.0).clamp(0.0, 0.80) * trim.len() as f32) as usize
        };
        self.pos_q16 = ((trim.start + offset) as u32) << 16;
        self.dac_phase = 1.0;
        self.scan_phase = 0.0;
        self.reverse = false;
        self.halted = false;
        self.first_tick = region != SampleRegion::default();
    }

    pub fn step_sample(
        &mut self,
        bank: &SampleBank,
        pitch_hz: f32,
        host_sr: f32,
        lock: &SoundLock,
    ) -> f32 {
        self.step_sample_gated(bank, pitch_hz, host_sr, lock, true)
    }

    pub fn step_sample_gated(
        &mut self,
        bank: &SampleBank,
        pitch_hz: f32,
        host_sr: f32,
        lock: &SoundLock,
        gate_high: bool,
    ) -> f32 {
        if self.halted {
            return 0.0;
        }

        let dt = 1.0 / host_sr.max(8_000.0);
        let clock_norm = lock_param(lock, 1, 0.42).clamp(0.0, 1.0);
        let chip_clock_hz = 4_000.0 + 44_000.0 * clock_norm;

        let bank_idx = selected_bank(lock);
        let active_len = bank.lengths[bank_idx].clamp(2, MAX_WAVE_LEN);
        let wave = &bank.waves[bank_idx][..active_len];
        let c4_rate = bank.c4_rates[bank_idx];
        let region = bank.regions[bank_idx];
        let trim = region.frames(active_len);
        let trim_start_q16 = (trim.start as u32) << 16;
        let trim_end_q16 = (trim.end as u32) << 16;
        if self.pos_q16 < trim_start_q16 || self.pos_q16 >= trim_end_q16 {
            self.pos_q16 = trim_start_q16;
            self.first_tick = true;
            self.reverse = false;
        }
        let (loop_start_q16, loop_end_q16, loop_mode) = if region.loop_enabled {
            self.reverse = false;
            let mode = if gate_high {
                SampleLoopMode::ForwardLoop
            } else {
                SampleLoopMode::OneShot
            };
            (trim_start_q16, trim_end_q16, mode)
        } else {
            let scan_rate = lock_param(lock, 6, 0.15).clamp(0.0, 1.0);
            self.scan_phase = (self.scan_phase + scan_rate * 1.8 * dt) % 1.0;
            let scan_mod = 0.5 + 0.5 * fast_sin_turns(self.scan_phase);
            let base_start = lock_param(lock, 4, 0.0).clamp(0.0, 0.80);
            let win_norm = lock_param(lock, 5, 0.85).clamp(0.0, 1.0);
            let min_win = 32.min(trim.len());
            let window = min_win + (win_norm * (trim.len() - min_win) as f32) as usize;
            let start = trim.start
                + ((base_start + 0.35 * scan_rate * scan_mod).clamp(0.0, 1.0)
                    * (trim.len() - window) as f32) as usize;
            let mode = SampleLoopMode::from_norm(lock_param(lock, 7, 0.55).clamp(0.0, 1.0));
            ((start as u32) << 16, ((start + window) as u32) << 16, mode)
        };

        let wave_frames_per_sec = c4_rate * (pitch_hz.clamp(20.0, 8_000.0) / C4_HZ);
        let samples_per_tick = wave_frames_per_sec / chip_clock_hz;
        let step_q16 = ((samples_per_tick * 65_536.0) as u32).clamp(64, 16 << 16);

        self.dac_phase += chip_clock_hz * dt;
        while self.dac_phase >= 1.0 {
            self.dac_phase -= 1.0;

            if core::mem::take(&mut self.first_tick) {
                // A newly trimmed voice begins on its first selected frame.
            } else if !self.reverse {
                let next = self.pos_q16.saturating_add(step_q16);
                if next >= loop_end_q16 {
                    match loop_mode {
                        SampleLoopMode::OneShot => {
                            self.halted = true;
                            self.held_dac_sample = 0.0;
                            return 0.0;
                        }
                        SampleLoopMode::ForwardLoop => {
                            let span = loop_end_q16.saturating_sub(loop_start_q16).max(1 << 16);
                            self.pos_q16 = loop_start_q16 + ((next - loop_start_q16) % span);
                        }
                        SampleLoopMode::PingPongLoop => {
                            self.reverse = true;
                            self.pos_q16 =
                                loop_end_q16.saturating_sub(step_q16).max(loop_start_q16);
                        }
                    }
                } else {
                    self.pos_q16 = next;
                }
            } else if self.pos_q16 <= loop_start_q16.saturating_add(step_q16) {
                self.reverse = false;
                self.pos_q16 = loop_start_q16;
            } else {
                self.pos_q16 -= step_q16;
            }

            let idx0 = (self.pos_q16 >> 16) as usize;
            let idx1 = if idx0 + 1 < trim.end {
                idx0 + 1
            } else if region == SampleRegion::default() || (region.loop_enabled && gate_high) {
                trim.start
            } else {
                idx0
            };
            let frac = ((self.pos_q16 & 0xFFFF) as f32) * (1.0 / 65_536.0);
            let s0 = wave[idx0] as f32 * (1.0 / 32_768.0);
            let s1 = wave[idx1] as f32 * (1.0 / 32_768.0);

            let interp = s0 + (s1 - s0) * (frac * clock_norm);
            let quant_levels = 64.0 + 1984.0 * clock_norm;
            self.held_dac_sample =
                (((interp * quant_levels) as i32 as f32) / quant_levels).clamp(-1.0, 1.0);
        }

        self.held_dac_sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct LoopTestMemory<'a> {
        pcm: &'a [i16],
        source_rate: f32,
        region_loop: bool,
    }

    impl ExtendedMemory for LoopTestMemory<'_> {
        fn bank(&self, _: usize) -> Option<ExtendedSample<'_>> {
            Some(ExtendedSample {
                pcm: self.pcm,
                c4_rate: self.source_rate,
                region: SampleRegion { loop_enabled: self.region_loop, ..SampleRegion::default() },
            })
        }

        fn bank_count(&self) -> usize { 1 }
    }

    fn test_step(
        voice: &mut ExtendedVoice,
        memory: &LoopTestMemory<'_>,
        mode: f32,
        attack: bool,
        gate: bool,
    ) -> f32 {
        let mut own = SoundLock::default();
        own.mask = 1 << 7;
        own.values[7] = mode;
        voice.step(
            memory, C4_HZ, 48_000.0, &SoundLock::default(), &own,
            attack.then_some(1.0), gate, SamplerWindow::Off,
        )
    }

    #[test]
    fn extended_ping_pong_reflects_at_pcm_endpoints() {
        let pcm: [i16; 32] = core::array::from_fn(|i| (i as i16 + 1) * 512);
        for (source_rate, num, den) in [
            (48_000.0, 1usize, 1usize),
            (24_000.0, 1, 2),
            (36_000.0, 3, 4),
            (6_024_000.0, 251, 2),
        ] {
            let memory = LoopTestMemory { pcm: &pcm, source_rate, region_loop: false };
            let mut voice = ExtendedVoice::default();
            let got: [f32; 256] = core::array::from_fn(|i| {
                test_step(&mut voice, &memory, 0.9, i == 0, true)
            });
            for (i, value) in got.into_iter().enumerate() {
                let upper = (pcm.len() - 1) * den;
                let phase = i * num % (2 * upper);
                let position = phase.min(2 * upper - phase) as f32 / den as f32;
                assert_eq!(value, (1.0 + position) / 64.0, "rate {source_rate}, frame {i}");
            }
        }
    }

    #[test]
    fn extended_ping_pong_one_frame_and_gate_release_finish_cleanly() {
        let memory = LoopTestMemory { pcm: &[8192], source_rate: 48_000.0, region_loop: false };
        let mut voice = ExtendedVoice::default();
        for i in 0..16 {
            assert_eq!(test_step(&mut voice, &memory, 0.9, i == 0, true), 0.25);
        }
        assert_eq!(test_step(&mut voice, &memory, 0.9, false, false), 0.25);
        assert_eq!(test_step(&mut voice, &memory, 0.9, false, false), 0.0);

        let memory = LoopTestMemory { pcm: &[4096, 8192, 12288], ..memory };
        assert!([0.125, 0.25, 0.375].into_iter().enumerate().all(|(i, expected)| {
            test_step(&mut voice, &memory, 0.9, i == 0, true) == expected
        }));
        // Already returning toward frame zero; on release don't bounce again.
        assert_eq!(test_step(&mut voice, &memory, 0.9, false, false), 0.25);
        assert_eq!(test_step(&mut voice, &memory, 0.9, false, false), 0.125);
        assert_eq!(test_step(&mut voice, &memory, 0.9, false, false), 0.0);
    }

    #[test]
    fn extended_sampler_forward_region_and_one_shot_keep_their_edges() {
        for (mode, region_loop, tail) in [
            (0.55, true, [0.25, 0.125]),
            (0.7, false, [0.25, 0.125]),
            (0.55, false, [0.1875, 0.0]),
            (0.1, true, [0.1875, 0.0]),
        ] {
            let memory = LoopTestMemory { pcm: &[4096, 8192, 12288], source_rate: 24_000.0, region_loop };
            let mut voice = ExtendedVoice::default();
            let out: [f32; 7] = core::array::from_fn(|i| test_step(&mut voice, &memory, mode, i == 0, true));
            assert_eq!(&out[..5], &[0.125, 0.1875, 0.25, 0.3125, 0.375]);
            assert_eq!(&out[5..], &tail);
        }
    }

    #[test]
    fn trimmed_sustain_wraps_inside_the_region_and_finishes_after_gate_off() {
        let mut bank = SampleBank::new();
        bank.load_pcm(
            0,
            &[-32768, -32768, 4096, 8192, 12288, 16384, -32768, -32768],
        );
        let mut region = SampleRegion {
            trim_start: 0.25,
            trim_end: 0.75,
            loop_enabled: true,
        };
        bank.set_region(0, region);
        let lock = SoundLock {
            mask: (1 << 1) | (1 << 3) | (1 << 7),
            values: [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            ..SoundLock::default()
        };
        let mut voice = VarClockSamplerVoice::default();
        voice.trigger(&bank, &lock);
        let mut wrapped = false;
        let mut last = voice.pos_q16;
        for _ in 0..32 {
            let sample = voice.step_sample_gated(&bank, C4_HZ, 96_000.0, &lock, true);
            assert!((0.125..=0.5).contains(&sample));
            assert!((2..6).contains(&(voice.pos_q16 >> 16)));
            wrapped |= voice.pos_q16 < last;
            last = voice.pos_q16;
        }
        assert!(wrapped && !voice.halted);
        for _ in 0..10 {
            let sample = voice.step_sample_gated(&bank, C4_HZ, 96_000.0, &lock, false);
            assert!((0.0..=0.5).contains(&sample));
            assert!(voice.pos_q16 >= last);
            last = voice.pos_q16;
        }
        assert!(voice.halted);

        region.trim_start = 1.0;
        region.trim_end = 0.25;
        assert_eq!(region.frames(8), 7..8);
        let previous = bank.regions[0];
        bank.set_region(0, region);
        assert_eq!(bank.regions[0], previous);
        region.trim_start = 0.25;
        assert_eq!(region.frames(8), 2..3);
    }

    #[test]
    fn variable_clock_and_custom_pcm_load_work() {
        let mut bank = SampleBank::new();
        let mut custom = [0i16; 4096];
        for (i, s) in custom.iter_mut().enumerate() {
            *s = if (i / 32) % 2 == 0 { 24_000 } else { -24_000 };
        }
        bank.load_pcm_with_rate(0, &custom, 24_000.0);
        assert_eq!(bank.lengths[0], 4096);

        let mut voice = VarClockSamplerVoice::default();
        let lock = SoundLock {
            machine: 4,
            mask: (1 << 1) | (1 << 3) | (1 << 5) | (1 << 7),
            values: [0.5, 0.25, 0.5, 0.0, 0.0, 1.0, 0.0, 0.50],
        };
        voice.trigger(&bank, &lock);
        let mut energy = 0.0_f32;
        for _ in 0..512 {
            let s = voice.step_sample(&bank, C4_HZ, 48_000.0, &lock);
            assert!(s.is_finite() && s.abs() <= 1.0);
            energy += s.abs();
        }
        assert!(energy > 10.0);
    }

    fn lock_with(values: [f32; 8]) -> SoundLock {
        SoundLock {
            machine: 4,
            mask: (1 << 1) | (1 << 3) | (1 << 4) | (1 << 5) | (1 << 6) | (1 << 7),
            values,
        }
    }

    #[test]
    fn from_norm_boundaries_map_to_expected_modes() {
        assert_eq!(SampleLoopMode::from_norm(-1.0), SampleLoopMode::OneShot);
        assert_eq!(SampleLoopMode::from_norm(0.0), SampleLoopMode::OneShot);
        assert_eq!(SampleLoopMode::from_norm(0.32), SampleLoopMode::OneShot);
        assert_eq!(SampleLoopMode::from_norm(0.33), SampleLoopMode::ForwardLoop);
        assert_eq!(SampleLoopMode::from_norm(0.65), SampleLoopMode::ForwardLoop);
        assert_eq!(SampleLoopMode::from_norm(0.66), SampleLoopMode::PingPongLoop);
        assert_eq!(SampleLoopMode::from_norm(1.0), SampleLoopMode::PingPongLoop);
        assert_eq!(SampleLoopMode::from_norm(1.5), SampleLoopMode::PingPongLoop);
    }

    #[test]
    fn default_bank_has_rom_waves_and_regions() {
        let bank = SampleBank::new();
        for b in 0..NUM_BANKS {
            assert_eq!(bank.lengths[b], ROM_WAVE_LEN);
            assert_eq!(bank.c4_rates[b], C4_HZ * 128.0);
            assert_eq!(bank.regions[b], SampleRegion::default());
        }
        assert!(bank.waves[0].iter().any(|&s| s != 0));
        assert_eq!(SampleBank::default().lengths, bank.lengths);
    }

    #[test]
    fn reset_rom_bank_restores_defaults() {
        let mut bank = SampleBank::new();
        bank.load_pcm(0, &[1, 2, 3, 4]);
        bank.set_region(0, SampleRegion { trim_start: 0.5, trim_end: 1.0, loop_enabled: true });
        bank.reset_rom_bank(0);
        assert_eq!(bank.lengths[0], ROM_WAVE_LEN);
        assert_eq!(bank.c4_rates[0], C4_HZ * 128.0);
        // Regions are not reset by reset_rom_bank.
        assert!(bank.regions[0].loop_enabled);
    }

    #[test]
    fn reset_rom_bank_out_of_range_is_noop() {
        let mut bank = SampleBank::new();
        bank.load_pcm(0, &[7, 7, 7]);
        let before = bank.lengths[0];
        bank.reset_rom_bank(NUM_BANKS);
        bank.reset_rom_bank(usize::MAX);
        assert_eq!(bank.lengths[0], before);
    }

    #[test]
    fn load_pcm_out_of_range_bank_is_noop() {
        let mut bank = SampleBank::new();
        let before = bank.lengths;
        bank.load_pcm(NUM_BANKS, &[1, 2, 3]);
        bank.load_pcm(usize::MAX, &[1, 2, 3]);
        assert_eq!(bank.lengths, before);
    }

    #[test]
    fn load_pcm_empty_is_noop() {
        let mut bank = SampleBank::new();
        let before = bank.lengths;
        bank.load_pcm(0, &[]);
        bank.load_pcm_with_rate(0, &[], 24_000.0);
        assert_eq!(bank.lengths, before);
    }

    #[test]
    fn load_pcm_truncates_to_max_wave_len() {
        let mut bank = SampleBank::new();
        let samples = vec![1234i16; MAX_WAVE_LEN + 100];
        bank.load_pcm(0, &samples);
        assert_eq!(bank.lengths[0], MAX_WAVE_LEN);
        assert_eq!(bank.waves[0][MAX_WAVE_LEN - 1], 1234);
    }

    #[test]
    fn load_pcm_zeroes_tail_after_short_load() {
        let mut bank = SampleBank::new();
        bank.load_pcm(0, &[100, -200, 300, -400]);
        assert_eq!(bank.lengths[0], 4);
        assert!(bank.waves[0][4..].iter().all(|&s| s == 0));
    }

    #[test]
    fn load_pcm_with_rate_clamps_c4_rate() {
        let mut bank = SampleBank::new();
        bank.load_pcm_with_rate(0, &[1, 2, 3], 100.0);
        assert_eq!(bank.c4_rates[0], 500.0);
        bank.load_pcm_with_rate(0, &[1, 2, 3], 1.0e9);
        assert_eq!(bank.c4_rates[0], 192_000.0);
        bank.load_pcm_with_rate(0, &[1, 2, 3], 48_000.0);
        assert_eq!(bank.c4_rates[0], 48_000.0);
    }

    #[test]
    fn set_region_rejects_invalid_region() {
        let mut bank = SampleBank::new();
        let before = bank.regions[0];
        bank.set_region(0, SampleRegion { trim_start: -0.1, trim_end: 1.0, loop_enabled: true });
        bank.set_region(0, SampleRegion { trim_start: 0.5, trim_end: 1.5, loop_enabled: false });
        assert_eq!(bank.regions[0], before);
        let valid = SampleRegion { trim_start: 0.25, trim_end: 0.75, loop_enabled: true };
        bank.set_region(0, valid);
        assert_eq!(bank.regions[0], valid);
    }

    #[test]
    fn set_region_out_of_range_bank_is_noop() {
        let mut bank = SampleBank::new();
        let before = bank.regions;
        bank.set_region(NUM_BANKS, SampleRegion { trim_start: 0.0, trim_end: 1.0, loop_enabled: true });
        assert_eq!(bank.regions, before);
    }

    #[test]
    fn region_frames_always_nonempty_and_in_range() {
        for &trim_start in &[0.0_f32, 0.25, 0.5, 0.9, 1.0] {
            for &trim_end in &[0.0_f32, 0.25, 0.5, 0.9, 1.0] {
                for &len in &[1_usize, 2, 8, 1024] {
                    let region = SampleRegion { trim_start, trim_end, loop_enabled: false };
                    let range = region.frames(len);
                    assert!(range.end > range.start, "empty range for {:?} len {}", region, len);
                    assert!(range.end <= len, "range end {} exceeds len {}", range.end, len);
                }
            }
        }
    }

    #[test]
    fn selected_bank_defaults_to_middle_bank() {
        let lock = SoundLock::default();
        assert_eq!(selected_bank(&lock), 2);
    }

    #[test]
    fn selected_bank_maps_slot_3_to_bank() {
        for (value, expected) in [
            (0.0, 0), (0.24, 0), (0.25, 1), (0.5, 2), (0.75, 3), (0.999, 3), (1.0, 3),
        ] {
            let lock = lock_with([0.0, 0.0, 0.0, value, 0.0, 0.0, 0.0, 0.0]);
            assert_eq!(selected_bank(&lock), expected, "value {value}");
        }
    }

    #[test]
    fn voice_step_is_finite_and_bounded() {
        let bank = SampleBank::new();
        let lock = lock_with([0.0, 0.42, 0.0, 0.5, 0.0, 0.85, 0.15, 0.55]);
        let mut voice = VarClockSamplerVoice::default();
        voice.trigger(&bank, &lock);
        for _ in 0..128 {
            let s = voice.step_sample(&bank, C4_HZ, 48_000.0, &lock);
            assert!(s.is_finite() && s.abs() <= 1.0);
        }
    }

    #[test]
    fn voice_is_deterministic_for_same_inputs() {
        let bank = SampleBank::new();
        let lock = lock_with([0.0, 0.42, 0.0, 0.5, 0.0, 0.85, 0.15, 0.55]);
        let mut voice_a = VarClockSamplerVoice::default();
        let mut voice_b = VarClockSamplerVoice::default();
        voice_a.trigger(&bank, &lock);
        voice_b.trigger(&bank, &lock);
        for _ in 0..128 {
            let sa = voice_a.step_sample(&bank, C4_HZ, 48_000.0, &lock);
            let sb = voice_b.step_sample(&bank, C4_HZ, 48_000.0, &lock);
            assert_eq!(sa.to_bits(), sb.to_bits());
        }
    }

    #[test]
    fn voice_step_handles_zero_pitch_and_host_sr() {
        let bank = SampleBank::new();
        let lock = lock_with([0.0, 0.42, 0.0, 0.5, 0.0, 0.85, 0.15, 0.55]);
        let mut voice = VarClockSamplerVoice::default();
        voice.trigger(&bank, &lock);
        let s = voice.step_sample(&bank, 0.0, 0.0, &lock);
        assert!(s.is_finite() && s.abs() <= 1.0);
    }

    #[test]
    fn voice_step_handles_extreme_lock_values() {
        let bank = SampleBank::new();
        let lock = lock_with([0.0, 1.0, 0.0, 1.0, 0.8, 1.0, 1.0, 1.0]);
        let mut voice = VarClockSamplerVoice::default();
        voice.trigger(&bank, &lock);
        for _ in 0..128 {
            let s = voice.step_sample(&bank, 8000.0, 48_000.0, &lock);
            assert!(s.is_finite() && s.abs() <= 1.0);
        }
    }

    #[test]
    fn voice_halts_after_one_shot_and_retrigger_resets_state() {
        let mut bank = SampleBank::new();
        bank.load_pcm(0, &[4096, 8192, 12288, 16384, -4096, -8192, -12288, -16384]);
        bank.set_region(0, SampleRegion { trim_start: 0.0, trim_end: 1.0, loop_enabled: true });
        let lock = lock_with([0.0, 0.42, 0.0, 0.0, 0.0, 0.85, 0.15, 0.55]);
        let mut voice = VarClockSamplerVoice::default();
        voice.trigger(&bank, &lock);
        let mut halted = false;
        for _ in 0..4096 {
            let s = voice.step_sample_gated(&bank, C4_HZ, 48_000.0, &lock, false);
            if s == 0.0 {
                halted = true;
                break;
            }
        }
        assert!(halted, "voice should halt after OneShot completes");
        let s = voice.step_sample_gated(&bank, C4_HZ, 48_000.0, &lock, false);
        assert_eq!(s, 0.0);
        // Re-trigger resets the voice.
        voice.trigger(&bank, &lock);
        let s = voice.step_sample_gated(&bank, C4_HZ, 48_000.0, &lock, true);
        assert!(s.is_finite() && s.abs() <= 1.0);
    }

    #[test]
    fn voice_retrigger_resets_to_fresh_state() {
        let bank = SampleBank::new();
        let lock = lock_with([0.0, 0.42, 0.0, 0.5, 0.0, 0.85, 0.15, 0.55]);
        let mut voice = VarClockSamplerVoice::default();
        voice.trigger(&bank, &lock);
        for _ in 0..64 {
            voice.step_sample(&bank, C4_HZ, 48_000.0, &lock);
        }
        voice.trigger(&bank, &lock);
        let mut fresh = VarClockSamplerVoice::default();
        fresh.trigger(&bank, &lock);
        for _ in 0..64 {
            let sa = voice.step_sample(&bank, C4_HZ, 48_000.0, &lock);
            let sb = fresh.step_sample(&bank, C4_HZ, 48_000.0, &lock);
            assert_eq!(sa.to_bits(), sb.to_bits());
        }
    }

    #[test]
    fn voice_with_invalid_region_uses_default_region() {
        let mut bank = SampleBank::new();
        // Invalid regions are rejected, so the default region is kept.
        bank.set_region(0, SampleRegion { trim_start: 2.0, trim_end: 3.0, loop_enabled: true });
        assert_eq!(bank.regions[0], SampleRegion::default());
        let lock = lock_with([0.0, 0.42, 0.0, 0.0, 0.0, 0.85, 0.15, 0.55]);
        let mut voice = VarClockSamplerVoice::default();
        voice.trigger(&bank, &lock);
        let s = voice.step_sample(&bank, C4_HZ, 48_000.0, &lock);
        assert!(s.is_finite() && s.abs() <= 1.0);
    }
}
