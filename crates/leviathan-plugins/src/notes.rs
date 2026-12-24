// SPDX-License-Identifier: BSD-3-Clause
//! Pitch and gate voltages in, note-on and note-off events out.
use crate::stage::BLOCK;

/// Voice 0 is the node's own jacks; the rest are the tracker lanes in order.
pub const VOICES: usize = 1 + LANES;
pub(crate) const LANES: usize = 8;
/// Far more than music needs. Past it, changes wait for the next block.
pub(crate) const MAX_NOTES: usize = 256;

/// One monophonic source of notes, sampled every frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Voice {
    /// One volt per octave. Zero is middle C.
    pub pitch_v: f32,
    pub gate: bool,
    /// Zero to ten volts.
    pub velocity_v: f32,
    /// Start the note again although the gate stayed high.
    pub retrigger: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Note {
    /// Frame inside the block.
    pub frame: u32,
    pub on: bool,
    pub key: u8,
    /// Unique to this note, so two lanes can hold the same key.
    pub id: i32,
    /// 0 to 1. Unused in releases.
    pub velocity: f32,
    /// Another voice still holds this key. MIDI cannot tell the two apart.
    pub shared: bool,
}

impl Note {
    /// The same note as a MIDI message on channel 1. None for a release that
    /// would also silence another voice on the same key.
    pub fn midi(&self) -> Option<[u8; 3]> {
        match (self.on, self.shared) {
            (true, _) => Some([0x90, self.key, (self.velocity * 127.0).round() as u8]),
            (false, true) => None,
            (false, false) => Some([0x80, self.key, 0]),
        }
    }
}

/// Turns held voltages into a block's worth of note events, without allocating.
pub(crate) struct Notes {
    held: [Option<(u8, i32)>; VOICES],
    next_id: i32,
    events: [Note; MAX_NOTES],
    len: usize,
}

impl Notes {
    pub fn new() -> Self {
        Self { held: [None; VOICES], next_id: 0, events: [Note::default(); MAX_NOTES], len: 0 }
    }

    pub fn events(&self) -> &[Note] { &self.events[..self.len] }

    /// The block has been played.
    pub fn clear(&mut self) { self.len = 0; }

    pub fn step(&mut self, frame: usize, index: usize, voice: Voice) {
        debug_assert!(frame < BLOCK);
        let held = self.held[index];
        let gate = voice.gate && voice.pitch_v.is_finite();
        if !gate && held.is_none() { return; }
        let key = gate.then(|| ((60.0 + voice.pitch_v * 12.0).clamp(0.0, 127.0) + 0.5) as u8);
        let same = held.map(|(key, _)| key) == key;
        // Leave the voice as it was when full, so no release is ever lost.
        if (same && !voice.retrigger) || self.len + 2 > MAX_NOTES { return; }
        // A new pitch under a held gate overlaps, which is how synths hear legato.
        let legato = held.is_some() && key.is_some() && !voice.retrigger;
        if !legato { self.release(frame, index); }
        if let Some(key) = key {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1).max(0);
            let velocity = if voice.velocity_v.is_finite() { voice.velocity_v * 0.1 } else { 0.8 };
            self.push(Note {
                frame: frame as u32, on: true, key, id,
                velocity: velocity.clamp(1.0 / 127.0, 1.0), shared: false,
            });
            if legato { self.release(frame, index); }
            self.held[index] = Some((key, id));
        }
    }

    fn release(&mut self, frame: usize, index: usize) {
        if let Some((key, id)) = self.held[index].take() {
            let shared = self.held.iter().flatten().any(|&(other, _)| other == key);
            self.push(Note { frame: frame as u32, on: false, key, id, velocity: 0.0, shared });
        }
    }

    fn push(&mut self, note: Note) {
        if let Some(slot) = self.events.get_mut(self.len) {
            *slot = note;
            self.len += 1;
        }
    }

    /// Drop the unplayed part of a block, but let go of every key the plugin
    /// may still be holding.
    pub fn release_all(&mut self) {
        let mut kept = 0;
        for i in 0..self.len {
            if !self.events[i].on {
                self.events[kept] = Note { frame: 0, ..self.events[i] };
                kept += 1;
            }
        }
        self.len = kept;
        for index in 0..VOICES { self.release(0, index); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(pitch_v: f32) -> Voice { Voice { pitch_v, gate: true, velocity_v: 5.0, retrigger: false } }
    fn heard(notes: &Notes) -> Vec<(u32, bool, u8)> {
        notes.events().iter().map(|n| (n.frame, n.on, n.key)).collect()
    }

    #[test]
    fn gates_pitches_and_retriggers_become_notes() {
        let mut notes = Notes::new();
        notes.step(0, 1, on(0.0));
        notes.step(1, 1, on(0.01));
        notes.step(2, 1, Voice { retrigger: true, ..on(0.0) });
        notes.step(3, 1, on(1.0));
        notes.step(4, 1, Voice::default());
        notes.step(5, 1, Voice::default());
        assert_eq!(heard(&notes), [
            (0, true, 60), (2, false, 60), (2, true, 60), (3, true, 72), (3, false, 60), (4, false, 72),
        ]);
        let e = notes.events();
        assert_eq!((e[0].velocity, e[0].id == e[1].id, e[2].id == e[4].id), (0.5, true, true));
        assert_ne!(e[0].id, e[2].id);
        notes.clear();
        notes.step(0, 1, on(f32::NAN));
        assert!(notes.events().is_empty());
    }

    #[test]
    fn lanes_on_one_key_say_when_it_is_still_held() {
        let mut notes = Notes::new();
        notes.step(0, 1, on(0.0));
        notes.step(0, 2, on(0.0));
        notes.step(9, 1, Voice::default());
        notes.step(9, 2, Voice::default());
        let released: Vec<_> = notes.events().iter().filter(|n| !n.on).map(|n| n.shared).collect();
        assert_eq!(released, [true, false]);
    }

    #[test]
    fn a_full_block_and_a_seek_never_strand_a_note() {
        let mut notes = Notes::new();
        let mut held = std::collections::BTreeSet::new();
        let mut play = |notes: &mut Notes| {
            for n in notes.events() {
                if n.on { held.insert(n.id); } else { held.remove(&n.id); }
            }
            notes.clear();
            held.len()
        };
        for frame in 0..BLOCK {
            for voice in 0..VOICES { notes.step(frame, voice, on((frame % 3) as f32)); }
        }
        assert!(notes.events().len() > MAX_NOTES - 2);
        assert_eq!(play(&mut notes), VOICES);
        // This release is still waiting when the seek throws the block away.
        notes.step(3, 4, Voice::default());
        notes.step(5, 4, on(2.0));
        notes.release_all();
        assert!(notes.events().iter().all(|n| n.frame == 0 && !n.on));
        assert_eq!(play(&mut notes), 0);
    }
}
