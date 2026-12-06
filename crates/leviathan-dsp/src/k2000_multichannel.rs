// SPDX-License-Identifier: BSD-3-Clause
//! Shared sounding-layer admission budget for 16 MIDI channels. Reuses the
//! standalone K2000 kernel and mono lifecycle; no tracker/rack integration.
use super::*;
use super::layers::{Allocation, AllocationError, ChannelGlobals};
use super::mono::MonoProgram;

pub const MIDI_CHANNELS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelError {
    InvalidChannel,
    ChannelBusy,
    Allocation(AllocationError),
}
impl From<AllocationError> for ChannelError {
    fn from(e: AllocationError) -> Self { Self::Allocation(e) }
}

#[derive(Clone, Debug)]
struct PolySlot {
    voice: K2000Voice,
    program: K2000Program,
    channel: usize,
    note: u8,
    gate: bool,
    age: u64,
    // Both source voices of a stereo layer share an event/layer identity.
    stereo_group: Option<usize>,
}

#[derive(Clone, Debug)]
struct Channel {
    controllers: K2000Controllers,
    globals: Option<ChannelGlobals>,
    mono: Option<MonoProgram>,
    mono_age: u64,
    held: [u64; 2],
}
impl Default for Channel {
    fn default() -> Self {
        Self {
            controllers: K2000Controllers::default(),
            globals: None, mono: None, mono_age: 0, held: [0; 2],
        }
    }
}
impl Channel {
    fn count(&self) -> u8 {
        (self.held[0].count_ones() + self.held[1].count_ones()).min(127) as u8
    }
    fn set_held(&mut self, note: u8, down: bool) {
        let word = (note / 64) as usize;
        let bit = 1u64 << (note % 64);
        if down { self.held[word] |= bit; } else { self.held[word] &= !bit; }
    }
}

#[derive(Clone, Copy, Debug)]
enum Victim { Poly(usize), Mono(usize, usize) }

/// One admission/stealing budget across all channels and both host modes.
/// N=24 is the K2000 sample-voice budget. A supported polyphonic stereo
/// layer consumes two slots with independent source and DSP state.
/// Per-channel mono runtime storage is fixed and independent of admission.
#[derive(Clone, Debug)]
pub struct MultiChannelPool<const N: usize = 24> {
    slots: [Option<PolySlot>; N],
    channels: [Channel; MIDI_CHANNELS],
    rate: f32,
    age: u64,
}
impl<const N: usize> MultiChannelPool<N> {
    pub fn new(rate: f32) -> Self {
        let mut pool = core::mem::MaybeUninit::uninit();
        Self::init(&mut pool, rate);
        // SAFETY: init has initialized the entire voice pool.
        unsafe { pool.assume_init() }
    }

    pub(crate) fn init(slot: &mut core::mem::MaybeUninit<Self>, rate: f32) -> &mut Self {
        init_fields!(slot, Self {
            slots => |slot| crate::init::array(slot, |_| None),
            channels => |slot| crate::init::array(slot, |_| Channel::default()),
            rate: if rate.is_finite() { rate.clamp(8_000.0, 384_000.0) } else { 48_000.0 },
            age: 0,
        })
    }

    pub(crate) fn reset(&mut self) {
        for slot in &mut self.slots {
            *slot = None;
        }
        for channel in &mut self.channels {
            *channel = Channel::default();
        }
        self.age = 0;
    }
    fn check_channel(channel: usize) -> Result<(), ChannelError> {
        if channel < MIDI_CHANNELS { Ok(()) } else { Err(ChannelError::InvalidChannel) }
    }
    fn check_note(note: u8, velocity: u8) -> Result<(), ChannelError> {
        if note <= 127 && velocity <= 127 { Ok(()) }
        else { Err(AllocationError::InvalidNote.into()) }
    }
    fn active(rt: &LayerRuntime) -> bool { rt.active && !rt.envs[0].is_finished() }
    fn poly_active(slot: &Option<PolySlot>) -> bool {
        slot.as_ref().is_some_and(|s| s.voice.is_active())
    }
    pub fn active_layers(&self) -> usize {
        self.slots.iter().filter(|s| Self::poly_active(s)).count()
            + self.channels.iter().filter_map(|c| c.mono.as_ref()).map(MonoProgram::active_layers).sum::<usize>()
    }
    pub fn channel_active_layers(&self, channel: usize) -> Result<usize, ChannelError> {
        Self::check_channel(channel)?;
        Ok(self.slots.iter().flatten().filter(|s| s.channel == channel && s.voice.is_active()).count()
            + self.channels[channel].mono.as_ref().map_or(0, MonoProgram::active_layers))
    }
    pub fn selected_key(&self, channel: usize) -> Result<Option<u8>, ChannelError> {
        Self::check_channel(channel)?;
        Ok(self.channels[channel].mono.as_ref().and_then(MonoProgram::selected_key))
    }
    pub fn controllers(&self, channel: usize) -> Result<K2000Controllers, ChannelError> {
        Self::check_channel(channel)?;
        Ok(self.channels[channel].controllers)
    }
    pub fn set_controllers(&mut self, channel: usize, next: K2000Controllers) -> Result<(), ChannelError> {
        Self::check_channel(channel)?;
        let ch = &mut self.channels[channel];
        if ch.controllers.sostenuto() != next.sostenuto() {
            for s in self.slots.iter_mut().flatten().filter(|s| s.channel == channel) {
                let rt = &mut s.voice.layers[0];
                rt.sostenuto_held = next.sostenuto() && rt.active && rt.key_down
                    && s.program.layers[0].zone.flags & LayerZone::FLAG_SOSTENUTO != 0;
                s.voice.prev_sostenuto = next.sostenuto();
            }
        }
        if let Some(m) = &mut ch.mono { m.set_controllers(next); }
        ch.controllers = next;
        Ok(())
    }
    pub fn panic_channel(&mut self, channel: usize) -> Result<(), ChannelError> {
        Self::check_channel(channel)?;
        for s in &mut self.slots {
            if s.as_ref().is_some_and(|s| s.channel == channel) { *s = None; }
        }
        let ch = &mut self.channels[channel];
        ch.held = [0; 2];
        if let Some(m) = &mut ch.mono { m.panic(); }
        Ok(())
    }
    pub fn panic(&mut self) {
        for channel in 0..MIDI_CHANNELS { let _ = self.panic_channel(channel); }
    }
    fn single(layer: K2000Layer, common: ProgramCommon) -> K2000Program {
        K2000Program { layers: [layer, K2000Layer::unpopulated(), K2000Layer::unpopulated()], common }
    }
    fn validate_poly(layers: &[K2000Layer], common: ProgramCommon) -> Result<(), ChannelError> {
        if common.flags & (ProgramCommon::FLAG_MONOPHONIC | ProgramCommon::FLAG_LEGATO | ProgramCommon::FLAG_PORTAMENTO) != 0 {
            return Err(AllocationError::UnsupportedCommon.into());
        }
        for l in layers.iter().filter(|l| l.zone.is_populated()) {
            if !Self::single(*l, common).is_valid() { return Err(AllocationError::InvalidProgram.into()); }
            if l.keymap.is_stereo() {
                // The compact output page has only two pans, not the four
                // required for a stereo keymap with a split-wire algorithm.
                // PCM banks are mono, so an identical PCM ID cannot address
                // distinct sides of a stereo sample object.
                if algorithm_is_split_output(l.algorithm)
                    || l.keymap.playback_mode() == PlaybackMode::LiveInput
                    || ((l.keymap.keymap1 as u8) >= 100 && l.keymap.keymap1 == l.keymap.keymap2)
                {
                    return Err(AllocationError::StereoKeymap.into());
                }
            }
        }
        Ok(())
    }
    fn busy(&self, channel: usize) -> bool {
        let ch = &self.channels[channel];
        (ch.held[0] | ch.held[1]) != 0 || ch.mono.as_ref().is_some_and(|m| m.held_keys() != 0 || m.active_layers() != 0)
            || self.slots.iter().flatten().any(|s| s.channel == channel && s.voice.is_active())
    }
    fn select_poly(&mut self, channel: usize, layers: &[K2000Layer], common: ProgramCommon) -> Result<(), ChannelError> {
        Self::validate_poly(layers, common)?;
        let next = ChannelGlobals::from_layers(layers, common)?;
        if self.channels[channel].mono.is_some() && self.busy(channel) { return Err(ChannelError::ChannelBusy); }
        let ch = &mut self.channels[channel];
        let same = match (&next, &ch.globals) {
            (None, None) => true,
            (Some(a), Some(b)) => a.same_definition(b),
            _ => false,
        };
        if !same && self.slots.iter().flatten().any(|s| s.channel == channel && s.voice.is_active() && s.voice.external_globals) {
            return Err(AllocationError::GlobalsBusy.into());
        }
        ch.mono = None;
        if !same { ch.globals = next; }
        Ok(())
    }
    /// Explicit program selection starts globals even before a note.
    /// Poly programs are supplied per event and captured in the allocated
    /// slots; replacing a sounding mono program or changing host mode is rejected.
    pub fn select_program(&mut self, channel: usize, program: &K2000Program) -> Result<(), ChannelError> {
        Self::check_channel(channel)?;
        if !program.is_valid() { return Err(AllocationError::InvalidProgram.into()); }
        if program.common.flags & ProgramCommon::FLAG_MONOPHONIC == 0 {
            return self.select_poly(channel, &program.layers, program.common);
        }
        if self.channels[channel].mono.as_ref().is_some_and(|m| m.program() == program) { return Ok(()); }
        let mut m = MonoProgram::new(*program, self.rate)?;
        if self.busy(channel) { return Err(ChannelError::ChannelBusy); }
        let ch = &mut self.channels[channel];
        m.set_controllers(ch.controllers);
        ch.globals = None;
        ch.mono = Some(m);
        Ok(())
    }
    pub fn select_drum_program(&mut self, channel: usize, program: &K2000DrumProgram) -> Result<(), ChannelError> {
        Self::check_channel(channel)?;
        self.select_poly(channel, &program.layers, program.common)
    }
    fn score(rt: &LayerRuntime, layer: &K2000Layer, ctl: K2000Controllers) -> f32 {
        let sustained = (ctl.sustain() && layer.zone.flags & LayerZone::FLAG_SUSTAIN != 0) || rt.sostenuto_held;
        let class = if rt.key_down { 100.0 } else if sustained { 60.0 } else { 15.0 };
        class + 25.0 * rt.envs[0].level.clamp(0.0, 1.0)
            + f32::from(127u8.saturating_sub(rt.note_midi)) * 0.05
    }
    fn victim(&self, protected: &[bool; N], protected_mono: Option<usize>) -> Option<Victim> {
        let mut best: Option<(Victim, f32, u64)> = None;
        let mut consider = |v, score, age| {
            if best.is_none_or(|(_, b, a)| score < b || (score == b && age < a)) { best = Some((v, score, age)); }
        };
        for (i, s) in self.slots.iter().enumerate() {
            if protected[i] { continue; }
            if let Some(s) = s.as_ref().filter(|s| s.voice.is_active()) {
                consider(Victim::Poly(i), Self::score(&s.voice.layers[0], &s.program.layers[0], self.channels[s.channel].controllers), s.age);
            }
        }
        for (c, ch) in self.channels.iter().enumerate() {
            if protected_mono == Some(c) { continue; }
            if let Some(m) = &ch.mono {
                for (i, rt) in m.voice.layers.iter().enumerate() {
                    if Self::active(rt) {
                        consider(Victim::Mono(c, i), Self::score(rt, &m.program().layers[i], ch.controllers), ch.mono_age);
                    }
                }
            }
        }
        best.map(|(v, _, _)| v)
    }
    fn cut_mono(&mut self, channel: usize, layer: usize) {
        if let Some(m) = &mut self.channels[channel].mono {
            let rt = &mut m.voice.layers[layer];
            rt.active = false;
            rt.key_down = false;
            rt.sostenuto_held = false;
        }
    }
    fn evict(&mut self, victim: Victim) -> usize {
        match victim {
            Victim::Poly(i) => {
                let Some(slot) = self.slots[i].take() else { return 0; };
                let mut count = usize::from(slot.voice.is_active());
                if let Some(group) = slot.stereo_group {
                    for other in &mut self.slots {
                        if other.as_ref().is_some_and(|s| s.channel == slot.channel
                            && s.age == slot.age && s.stereo_group == Some(group)) {
                            if Self::poly_active(other) { count += 1; }
                            *other = None;
                        }
                    }
                }
                count
            }
            Victim::Mono(c, i) => { self.cut_mono(c, i); 1 }
        }
    }
    /// A mono retarget happens synchronously, before any frame can render.
    /// Admit in layer order, protect its admitted layers and evict existing
    /// layers across all other channels until the shared budget is met.
    fn admit_mono(&mut self, channel: usize) -> Allocation {
        let mut result = Allocation::default();
        self.age = self.age.wrapping_add(1);
        self.channels[channel].mono_age = self.age;
        for i in 0..PROGRAM_LAYERS {
            let active = self.channels[channel].mono.as_ref().is_some_and(|m| Self::active(&m.voice.layers[i]));
            if active {
                if result.started == N {
                    self.cut_mono(channel, i);
                    result.capacity_dropped += 1;
                } else { result.started += 1; }
            }
        }
        while self.active_layers() > N {
            let Some(v) = self.victim(&[false; N], Some(channel)) else { break; };
            result.stolen += self.evict(v);
        }
        debug_assert!(self.active_layers() <= N);
        result
    }
    pub fn note_on(&mut self, channel: usize, program: &K2000Program, note: u8, velocity: u8) -> Result<Allocation, ChannelError> {
        Self::check_channel(channel)?;
        Self::check_note(note, velocity)?;
        if velocity == 0 { return self.note_off(channel, note, 64); }
        self.select_program(channel, program)?;
        if let Some(m) = &mut self.channels[channel].mono {
            m.note_on(note, velocity)?;
            return Ok(self.admit_mono(channel));
        }
        self.start_poly(channel, &program.layers, program.common, note, velocity)
    }
    pub fn drum_note_on(&mut self, channel: usize, program: &K2000DrumProgram, note: u8, velocity: u8) -> Result<Allocation, ChannelError> {
        Self::check_channel(channel)?;
        Self::check_note(note, velocity)?;
        if velocity == 0 { return self.note_off(channel, note, 64); }
        self.select_drum_program(channel, program)?;
        self.start_poly(channel, &program.layers, program.common, note, velocity)
    }
    fn start_poly(&mut self, channel: usize, layers: &[K2000Layer], common: ProgramCommon, note: u8, velocity: u8) -> Result<Allocation, ChannelError> {
        self.channels[channel].set_held(note, true);
        self.age = self.age.wrapping_add(1);
        let mut protected = [false; N];
        let mut result = Allocation::default();
        let ctl = self.channels[channel].controllers;
        let count = self.channels[channel].count();
        let globals = self.channels[channel].globals.as_ref().map(|g| g.state);
        for (layer_idx, layer) in layers.iter().enumerate().filter(|(_, l)| l.zone.is_populated()) {
            if note < layer.zone.lo_key || note > layer.zone.hi_key || velocity < layer.zone.lo_vel || velocity > layer.zone.hi_vel { continue; }
            let stereo = layer.keymap.is_stereo();
            let cost = if stereo { 2 } else { 1 };
            let mut candidates: [Option<PolySlot>; 2] = [None, None];
            for (side, candidate) in candidates.iter_mut().take(cost).enumerate() {
                let mut spec = *layer;
                if stereo {
                    spec.keymap.mode_flags &= !0x08;
                    if side == 1 {
                        spec.keymap.keymap1 = layer.keymap.keymap2;
                        spec.output.upper_pan = layer.output.lower_pan;
                    }
                }
                let program = Self::single(spec, common);
                let mut voice = K2000Voice::new();
                voice.active_channel_notes = count;
                if let Some(g) = globals { voice.global = g; voice.external_globals = true; }
                voice.note_on(&program, note, velocity, self.rate, ctl);
                if voice.is_active() {
                    voice.prev_sostenuto = ctl.sostenuto();
                    *candidate = Some(PolySlot { voice, program, channel, note, gate: true, age: self.age,
                        stereo_group: if stereo { Some(layer_idx) } else { None } });
                }
            }
            // Evaluate both sides before spending capacity; no half-layer.
            if candidates.iter().take(cost).any(Option::is_none) { continue; }
            let available = N - protected.iter().filter(|&&p| p).count();
            if cost > available {
                result.capacity_dropped += cost;
                if layer.zone.flags & LayerZone::FLAG_OPAQUE != 0 { break; }
                continue;
            }
            while self.active_layers() > N - cost {
                let Some(v) = self.victim(&protected, None) else { break; };
                result.stolen += self.evict(v);
            }
            if self.active_layers() > N - cost {
                result.capacity_dropped += cost;
            } else {
                for candidate in candidates.into_iter().take(cost) {
                    let i = (0..N).find(|&i| !protected[i] && !Self::poly_active(&self.slots[i]))
                        .expect("admission budget guarantees free source slot");
                    self.slots[i] = candidate;
                    protected[i] = true;
                    result.started += 1;
                }
            }
            if layer.zone.flags & LayerZone::FLAG_OPAQUE != 0 { break; }
        }
        debug_assert!(self.active_layers() <= N);
        Ok(result)
    }
    /// A mono fallback can activate newly eligible layers and therefore
    /// returns admission statistics just like note-on.
    pub fn note_off(&mut self, channel: usize, note: u8, velocity: u8) -> Result<Allocation, ChannelError> {
        Self::check_channel(channel)?;
        Self::check_note(note, velocity)?;
        let ch = &mut self.channels[channel];
        if let Some(m) = &mut ch.mono {
            let before = m.selected_key();
            m.note_off(note, velocity)?;
            if m.selected_key().is_some() && before != m.selected_key() { return Ok(self.admit_mono(channel)); }
            return Ok(Allocation::default());
        }
        ch.set_held(note, false);
        let ctl = ch.controllers;
        for s in self.slots.iter_mut().flatten().filter(|s| s.channel == channel && s.note == note && s.gate) {
            s.gate = false;
            s.voice.note_off(&s.program, velocity, self.rate, ctl);
        }
        Ok(Allocation::default())
    }
    pub fn render_frame(&mut self, bus_word: Option<u8>, sample_bank: Option<&SampleBank>, extended: Option<&dyn ExtendedMemory>) -> [f32; 2] {
        let mut mix = [0.0; 2];
        let mut counts = [0u8; MIDI_CHANNELS];
        for (i, ch) in self.channels.iter_mut().enumerate() {
            if let Some(m) = &mut ch.mono {
                let pair = m.render_frame(bus_word, sample_bank, extended);
                mix[0] += pair[0]; mix[1] += pair[1];
            } else {
                counts[i] = ch.count();
                if let Some(g) = &mut ch.globals { g.step(self.rate, ch.controllers, bus_word, counts[i]); }
            }
        }
        for slot in &mut self.slots {
            let Some(s) = slot else { continue; };
            if !s.voice.is_active() { *slot = None; continue; }
            let ch = &self.channels[s.channel];
            s.voice.active_channel_notes = counts[s.channel];
            if s.voice.external_globals {
                if let Some(g) = &ch.globals { s.voice.global = g.state; }
            }
            let pair = s.voice.step_stereo(&s.program, self.rate, s.gate, ch.controllers, bus_word,
                sample_bank, extended, K2000AudioInput::InternalKeymap, None);
            mix[0] += pair[0]; mix[1] += pair[1];
        }
        mix
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn three(mono: bool) -> K2000Program {
        let mut p = K2000Program::default();
        p.layers = [p.layers[0]; 3];
        if mono { p.common.flags |= ProgramCommon::FLAG_MONOPHONIC | ProgramCommon::FLAG_LEGATO; }
        p
    }
    #[test]
    fn shared_24_budget_across_channels_and_modes() {
        let mut pool = MultiChannelPool::<24>::new(48000.0);
        let poly = three(false);
        let mono = three(true);
        for ch in 0..7 {
            assert_eq!(pool.note_on(ch, &poly, 60, 100).unwrap().started, 3);
        }
        assert_eq!(pool.note_on(7, &mono, 60, 100).unwrap().started, 3);
        assert_eq!(pool.active_layers(), 24);
        assert_eq!(pool.note_on(7, &mono, 67, 100).unwrap().stolen, 0);
        assert_eq!(pool.selected_key(7).unwrap(), Some(67));
        pool.note_off(0, 60, 64).unwrap();
        assert_eq!(pool.note_on(8, &poly, 72, 100).unwrap().stolen, 3);
        assert_eq!(pool.channel_active_layers(0).unwrap(), 0);
        assert_eq!(pool.channel_active_layers(1).unwrap(), 3);
        assert_eq!(pool.active_layers(), 24);
        assert!(pool.render_frame(None, None, None).iter().all(|v| v.is_finite()));
        pool.panic_channel(7).unwrap();
        assert_eq!(pool.active_layers(), 21);
        assert_eq!(pool.selected_key(7).unwrap(), None);
    }
    #[test]
    fn mono_stealing_and_fallback_obey_small_budget() {
        let mut pool = MultiChannelPool::<2>::new(48000.0);
        let mono = three(true);
        let poly = K2000Program::default();
        let a = pool.note_on(0, &mono, 60, 100).unwrap();
        assert_eq!(a, Allocation { started: 2, stolen: 0, capacity_dropped: 1 });
        pool.note_on(0, &mono, 67, 100).unwrap();
        assert_eq!(pool.note_on(1, &poly, 64, 100).unwrap().stolen, 1);
        assert_eq!(pool.channel_active_layers(0).unwrap(), 1);
        assert_eq!(pool.note_off(0, 67, 64).unwrap().stolen, 1);
        assert_eq!(pool.selected_key(0).unwrap(), Some(60));
        assert_eq!(pool.channel_active_layers(0).unwrap(), 2);
        assert_eq!(pool.channel_active_layers(1).unwrap(), 0);
        assert_eq!(pool.active_layers(), 2);
    }
    #[test]
    fn channel_note_and_controller_isolation_and_global_phase() {
        let mut pool = MultiChannelPool::<6>::new(48000.0);
        let mut p = K2000Program::default();
        p.common.flags |= ProgramCommon::FLAG_GLOBALS;
        p.layers[0].lfos[1] = LfoSpec { min_rate: encode_lfo_rate_hz(5.0), max_rate: encode_lfo_rate_hz(5.0), rate_ctl: ControlSource::Off, shape: LfoShape::Sine, phase: 64 };
        pool.select_program(0, &p).unwrap();
        for _ in 0..32 { pool.render_frame(None, None, None); }
        pool.select_program(1, &p).unwrap();
        let phase = pool.channels[0].globals.as_ref().unwrap().state.lfo2.phase;
        pool.note_on(0, &p, 60, 100).unwrap();
        assert_eq!(pool.channels[0].globals.as_ref().unwrap().state.lfo2.phase, phase);
        pool.note_on(1, &p, 60, 100).unwrap();
        let mut ctl = pool.controllers(0).unwrap();
        ctl.pedals |= K2000Controllers::PEDAL_SOSTENUTO;
        pool.set_controllers(0, ctl).unwrap();
        pool.note_on(0, &p, 62, 100).unwrap();
        pool.note_off(0, 60, 64).unwrap();
        pool.render_frame(None, None, None);
        let a = pool.slots.iter().flatten().find(|s| s.channel == 0 && s.note == 60).unwrap();
        let b = pool.slots.iter().flatten().find(|s| s.channel == 1 && s.note == 60).unwrap();
        let c = pool.slots.iter().flatten().find(|s| s.channel == 0 && s.note == 62).unwrap();
        assert!(!a.gate && a.voice.layers[0].sostenuto_held);
        assert!(b.gate && !b.voice.layers[0].sostenuto_held);
        assert!(c.gate && !c.voice.layers[0].sostenuto_held);
        assert_eq!(a.voice.global.lfo2_out, c.voice.global.lfo2_out);
        assert_ne!(a.voice.global.lfo2_out, b.voice.global.lfo2_out);
        assert!(!pool.controllers(1).unwrap().sostenuto());
    }
    #[test]
    fn invalid_and_busy_changes_are_non_destructive() {
        let mut pool = MultiChannelPool::<4>::new(48000.0);
        let poly = K2000Program::default();
        let mono = three(true);
        pool.note_on(0, &poly, 60, 100).unwrap();
        assert_eq!(pool.select_program(0, &mono), Err(ChannelError::ChannelBusy));
        assert_eq!(pool.note_on(16, &poly, 60, 100), Err(ChannelError::InvalidChannel));
        assert_eq!(pool.note_on(0, &poly, 128, 100), Err(AllocationError::InvalidNote.into()));
        let mut stereo = poly;
        stereo.layers[0].keymap.mode_flags |= 8;
        stereo.layers[0].keymap.keymap1 = KeymapId::SampleBank0;
        stereo.layers[0].keymap.keymap2 = KeymapId::SampleBank0;
        assert_eq!(pool.note_on(0, &stereo, 60, 100), Err(AllocationError::StereoKeymap.into()));
        assert_eq!(pool.active_layers(), 1);
        pool.panic_channel(0).unwrap();
        pool.note_on(0, &mono, 60, 100).unwrap();
        assert_eq!(pool.select_program(0, &poly), Err(ChannelError::ChannelBusy));
        pool.panic();
        assert_eq!(pool.active_layers(), 0);
    }
    fn stereo_program() -> K2000Program {
        let mut p = K2000Program::default();
        let l = &mut p.layers[0];
        l.keymap.mode_flags |= 8;
        l.keymap.keymap1 = KeymapId::SampleBank0;
        l.keymap.keymap2 = KeymapId::SampleBank1;
        l.output.upper_pan = -64;
        l.output.lower_pan = 64;
        l.output.pan_mode_pair = PanMode::Fixed as u8;
        p
    }
    #[test]
    fn stereo_pairs_admit_and_steal_atomically() {
        let p = stereo_program();
        let mono = K2000Program::default();
        let mut one = MultiChannelPool::<1>::new(48000.0);
        one.note_on(0, &mono, 60, 100).unwrap();
        assert_eq!(one.note_on(1, &p, 60, 100).unwrap(),
            Allocation { started: 0, stolen: 0, capacity_dropped: 2 });
        assert_eq!(one.channel_active_layers(0).unwrap(), 1);
        let mut pool = MultiChannelPool::<3>::new(48000.0);
        assert_eq!(pool.note_on(0, &p, 60, 100).unwrap().started, 2);
        pool.note_on(1, &mono, 65, 100).unwrap();
        pool.note_off(0, 60, 64).unwrap();
        assert_eq!(pool.note_on(2, &mono, 70, 100).unwrap().stolen, 2);
        assert_eq!(pool.channel_active_layers(0).unwrap(), 0);
        assert_eq!(pool.active_layers(), 2);
        let mut full = MultiChannelPool::<24>::new(48000.0);
        for note in 60..72 { assert_eq!(full.note_on(0, &p, note, 100).unwrap().started, 2); }
        assert_eq!(full.active_layers(), 24);
        assert_eq!(full.note_on(0, &p, 72, 100).unwrap().stolen, 2);
        assert_eq!(full.active_layers(), 24);
    }
    #[test]
    fn stereo_pcm_sides_use_distinct_state_and_pan() {
        use crate::sampler::{ExtendedSample, SampleRegion};
        struct Memory { left: [i16; 128], right: [i16; 128] }
        impl ExtendedMemory for Memory {
            fn bank(&self, idx: usize) -> Option<ExtendedSample<'_>> {
                let pcm = match idx { 0 => &self.left, 1 => &self.right, _ => return None };
                Some(ExtendedSample { pcm, c4_rate: 48000.0, region: SampleRegion::default() })
            }
        }
        let p = stereo_program();
        for right_only in [false, true] {
            let mem = Memory {
                left: if right_only { [0; 128] } else { [16000; 128] },
                right: if right_only { [16000; 128] } else { [0; 128] },
            };
            let mut pool = MultiChannelPool::<2>::new(48000.0);
            pool.note_on(0, &p, 60, 100).unwrap();
            let mut energy = [0.0; 2];
            for _ in 0..128 {
                let out = pool.render_frame(None, None, Some(&mem));
                for i in 0..2 { energy[i] += out[i] * out[i]; }
            }
            let active = usize::from(right_only);
            assert!(energy[active] > 0.0, "{energy:?}");
            assert_eq!(energy[1-active], 0.0, "{energy:?}");
        }
    }
    #[test]
    fn stereo_layer_does_not_consume_partial_remainder_of_event() {
        let mut p = stereo_program();
        p.layers[1] = p.layers[0];
        let mut pool = MultiChannelPool::<3>::new(48000.0);
        assert_eq!(pool.note_on(0, &p, 60, 100).unwrap(),
            Allocation { started: 2, stolen: 0, capacity_dropped: 2 });
        assert_eq!(pool.active_layers(), 2);
    }
    #[test]
    fn drum_zones_and_zero_capacity() {
        let drum = K2000DrumProgram { layers: [K2000Layer::default(); 32], common: ProgramCommon::default() };
        let mut pool = MultiChannelPool::<24>::new(48000.0);
        assert_eq!(pool.drum_note_on(9, &drum, 48, 100).unwrap(),
            Allocation { started: 24, stolen: 0, capacity_dropped: 8 });
        let mut empty = MultiChannelPool::<0>::new(48000.0);
        assert_eq!(empty.note_on(0, &three(true), 60, 100).unwrap().capacity_dropped, 3);
        assert_eq!(empty.note_on(1, &three(false), 60, 100).unwrap().capacity_dropped, 3);
        assert_eq!(empty.render_frame(None, None, None), [0.0; 2]);
    }
    #[test]
    fn new_clamps_rate_to_supported_range() {
        assert_eq!(MultiChannelPool::<2>::new(f32::NAN).rate, 48_000.0);
        assert_eq!(MultiChannelPool::<2>::new(f32::INFINITY).rate, 48_000.0);
        assert_eq!(MultiChannelPool::<2>::new(1.0).rate, 8_000.0);
        assert_eq!(MultiChannelPool::<2>::new(1_000_000.0).rate, 384_000.0);
        assert_eq!(MultiChannelPool::<2>::new(44_100.0).rate, 44_100.0);
    }
    #[test]
    fn invalid_channel_queries_return_error() {
        let pool = MultiChannelPool::<4>::new(48_000.0);
        assert_eq!(pool.selected_key(16), Err(ChannelError::InvalidChannel));
        assert_eq!(pool.controllers(16), Err(ChannelError::InvalidChannel));
        assert_eq!(pool.channel_active_layers(16), Err(ChannelError::InvalidChannel));
    }
    #[test]
    fn poly_note_on_starts_default_program_layer() {
        let mut pool = MultiChannelPool::<4>::new(48_000.0);
        let poly = K2000Program::default();
        let a = pool.note_on(0, &poly, 60, 100).unwrap();
        assert_eq!(a.started, 1);
        assert_eq!(pool.active_layers(), 1);
        assert_eq!(pool.channel_active_layers(0).unwrap(), 1);
    }
    #[test]
    fn zero_capacity_pool_reports_dropped_layers_and_silent_render() {
        let mut pool = MultiChannelPool::<0>::new(48_000.0);
        let poly = K2000Program::default();
        let a = pool.note_on(0, &poly, 60, 100).unwrap();
        assert_eq!(a.started, 0);
        assert_eq!(a.capacity_dropped, 1);
        assert_eq!(pool.active_layers(), 0);
        assert_eq!(pool.render_frame(None, None, None), [0.0; 2]);
    }
    #[test]
    fn render_output_is_finite_for_active_voice() {
        let mut pool = MultiChannelPool::<4>::new(48_000.0);
        let poly = K2000Program::default();
        pool.note_on(0, &poly, 60, 100).unwrap();
        let out = pool.render_frame(None, None, None);
        assert!(out[0].is_finite() && out[1].is_finite());
    }
    #[test]
    fn same_sequence_renders_deterministically() {
        let poly = K2000Program::default();
        let mut a = MultiChannelPool::<4>::new(48_000.0);
        let mut b = MultiChannelPool::<4>::new(48_000.0);
        for pool in [&mut a, &mut b] {
            pool.note_on(0, &poly, 60, 100).unwrap();
            pool.note_on(1, &poly, 64, 90).unwrap();
        }
        for _ in 0..8 {
            assert_eq!(a.render_frame(None, None, None), b.render_frame(None, None, None));
        }
    }
}
