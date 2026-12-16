use crate::{CvFrame, EngineConfig, Pattern, PatternTiming, TrackerEvaluator};

pub const MAX_CHAIN_ENTRIES: usize = 64;

pub const MAX_PASSES: u8 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize), serde(default))]
pub struct ChainOverrides {
    #[cfg_attr(feature="serde",serde(skip_serializing_if="crate::process::Clips::empty"))]
    pub processes: crate::process::Clips,
    /// One-based visual scene slot. Zero keeps the pattern's visual controls.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "no_interval"))]
    pub scene: u8,
    /// One-based host performance track. Zero leaves live controls alone.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "no_gestures"))]
    pub gestures: u32,
    pub mute_mask: u8,
    pub transpose: i8,
    /// Total plays including the first one.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "one_pass"))]
    pub repeats: u8,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "no_interval"))]
    pub fill_every: u8,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "not_last"))]
    pub fill_last: bool,
}

#[cfg(feature = "serde")]
fn no_gestures(id: &u32) -> bool { *id == 0 }
#[cfg(feature = "serde")]
fn one_pass(n: &u8) -> bool { *n == 1 }
#[cfg(feature = "serde")]
fn no_interval(n: &u8) -> bool { *n == 0 }
#[cfg(feature = "serde")]
fn not_last(value: &bool) -> bool { !*value }

impl Default for ChainOverrides {
    fn default() -> Self {
        Self { processes: Default::default(), gestures: 0, scene: 0, mute_mask: 0, transpose: 0, repeats: 1, fill_every: 0, fill_last: false }
    }
}

impl ChainOverrides {
    pub fn is_valid(self) -> bool {
        self.processes.valid() && self.scene <= 16 && (-48..=48).contains(&self.transpose)
            && (1..=MAX_PASSES).contains(&self.repeats)
            && self.fill_every <= self.repeats
    }

    /// One-based within this entry. Manual FILL can also enable any pass.
    pub fn fills(self, pass: u8) -> bool {
        pass != 0 && pass <= self.repeats && ((self.fill_last && pass == self.repeats)
            || (self.fill_every != 0 && pass % self.fill_every == 0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatternChain {
    entries: [u8; MAX_CHAIN_ENTRIES],
    overrides: [ChainOverrides; MAX_CHAIN_ENTRIES],
    len: usize,
}

impl Default for PatternChain {
    fn default() -> Self {
        Self {
            entries: [0; MAX_CHAIN_ENTRIES],
            overrides: [ChainOverrides::default(); MAX_CHAIN_ENTRIES],
            len: 0,
        }
    }
}

impl PatternChain {
    pub fn as_slice(&self) -> &[u8] {
        &self.entries[..self.len]
    }

    /// Expand lazily for file writers without changing the 64-slot editor.
    pub fn passes(&self) -> impl Iterator<Item = (u8, ChainOverrides, u8)> + '_ {
        self.as_slice().iter().zip(&self.overrides).flat_map(|(&id, &settings)| {
            (1..=settings.repeats).map(move |pass| (id, settings, pass))
        })
    }

    pub fn push(&mut self, pattern: u8) -> bool {
        self.push_with_overrides(pattern, ChainOverrides::default())
    }

    pub fn push_with_overrides(&mut self, pattern: u8, overrides: ChainOverrides) -> bool {
        if self.len == MAX_CHAIN_ENTRIES || !overrides.is_valid() {
            return false;
        }
        self.entries[self.len] = pattern;
        self.overrides[self.len] = overrides;
        self.len += 1;
        true
    }

    pub fn pop(&mut self) -> Option<u8> {
        self.len = self.len.checked_sub(1)?;
        self.overrides[self.len] = ChainOverrides::default();
        Some(core::mem::take(&mut self.entries[self.len]))
    }

    pub fn entry_overrides(&self, index: usize) -> Option<ChainOverrides> {
        self.overrides[..self.len].get(index).copied()
    }

    pub fn has_overrides(&self) -> bool {
        self.overrides[..self.len].iter().any(|&entry| entry != ChainOverrides::default())
    }

    pub fn set_entry_overrides(&mut self, index: usize, overrides: ChainOverrides) {
        if index < self.len && overrides.is_valid() {
            self.overrides[index] = overrides;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchTarget {
    Pattern(usize),
    Chain,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SongStatus {
    pub pattern: usize,
    pub chain_entry: Option<usize>,
    pub queued: Option<LaunchTarget>,
    /// One-based pass, or zero outside chain playback.
    pub chain_pass: u8,
    pub auto_fill: bool,
    /// Inclusive chain addresses, only during a local section audition.
    pub section: Option<(u8, u8)>,
}

/// Adds pattern-local timing and launches to a single continuous sample clock.
pub struct SongPlayer {
    pub evaluator: TrackerEvaluator,
    chain: PatternChain,
    chain_entry: Option<usize>,
    chain_pass: u8,
    queued: Option<LaunchTarget>,
    section: Option<(u8, u8)>,
    pattern_start_beat: f64,
    timing: Option<PatternTiming>,
    previous_plays: u32,
    needs_retrigger: bool,
    seek_edge: Option<crate::process::Edge>,
}

impl SongPlayer {
    pub fn new(config: EngineConfig) -> Self {
        Self {
            evaluator: TrackerEvaluator::new(config),
            chain: PatternChain::default(),
            chain_entry: None,
            chain_pass: 0,
            queued: None,
            section: None,
            pattern_start_beat: 0.0,
            timing: None,
            previous_plays: 0,
            needs_retrigger: true,
            seek_edge: None,
        }
    }

    pub fn status(&self) -> SongStatus {
        SongStatus {
            pattern: self.evaluator.active_pattern,
            chain_entry: self.chain_entry,
            section: self.section,
            queued: self.queued,
            chain_pass: self.chain_pass,
            auto_fill: self.chain_entry.and_then(|i| self.chain.entry_overrides(i))
                .is_some_and(|settings| settings.fills(self.chain_pass)),
        }
    }

    /// Get the transport beat and pattern-local row even while CV output is stopped.
    pub fn cursor_position(&self, patterns: &[Pattern]) -> (f64, usize) {
        let beat = self.evaluator.clock.beat();
        let row = patterns.get(self.evaluator.active_pattern).map_or(0, |pattern| {
            pattern.timing().position_at(beat - self.pattern_start_beat).2
        });
        (beat, row)
    }

    pub fn set_chain(&mut self, chain: PatternChain) {
        self.section = None;
        self.chain = chain;
        if chain.as_slice().is_empty() {
            self.chain_entry = None;
            self.chain_pass = 0;
            if self.queued == Some(LaunchTarget::Chain) {
                self.queued = None;
            }
        }
    }

    pub fn invalidate_pattern_timing(&mut self, pattern_index: usize) {
        if pattern_index == self.evaluator.active_pattern {
            self.timing = None;
        }
    }

    fn resolve(
        &self,
        target: LaunchTarget,
        pattern_count: usize,
    ) -> Option<(usize, Option<usize>)> {
        let (pattern, entry) = match target {
            LaunchTarget::Pattern(pattern) => (pattern, None),
            LaunchTarget::Chain => (usize::from(*self.chain.as_slice().first()?), Some(0)),
        };
        (pattern < pattern_count).then_some((pattern, entry))
    }

    pub fn launch(&mut self, target: LaunchTarget, pattern_count: usize) {
        let Some((pattern, entry)) = self.resolve(target, pattern_count) else {
            return;
        };
        self.section = None;
        if self.evaluator.playing {
            self.queued = Some(target);
        } else {
            self.queued = None;
            self.select(pattern, entry, self.evaluator.clock.beat());
        }
    }

    /// Cue the original entry, retaining its scene, gesture and repeat indices.
    /// A missing end continues through the whole chain. Never edits the score.
    pub fn cue_entry(&mut self, first: usize, end: Option<usize>, pattern_count: usize) -> bool {
        let entries = self.chain.as_slice();
        let last = end.unwrap_or(first);
        if self.evaluator.playing || first > last || last >= entries.len()
            || entries[first..=last].iter().any(|&id| usize::from(id) >= pattern_count)
        {
            return false;
        }
        self.section = end.map(|i| (first as u8, i as u8));
        self.queued = None;
        self.select(usize::from(entries[first]), Some(first), self.evaluator.clock.beat());
        true
    }

    /// Seek while paused. The score clock jumps to the swung row. Simulation
    /// history is explicitly restarted or carried, never replayed in the callback.
    pub fn seek_song(&mut self, patterns: &[Pattern], at: crate::process::Address, carry: bool) -> bool {
        let Some(entry) = self.chain.entry_overrides(at.entry) else { return false; };
        if self.evaluator.playing || at.pass >= usize::from(entry.repeats) { return false; }
        let mut start = 0.;
        for (index, &id) in self.chain.as_slice()[..at.entry].iter().enumerate() {
            let Some(p) = patterns.get(usize::from(id)) else { return false; };
            start += p.duration_beats() * f64::from(self.chain.overrides[index].repeats);
        }
        let id = usize::from(self.chain.entries[at.entry]);
        let Some(p) = patterns.get(id) else { return false; };
        let timing = p.timing();
        if at.row >= timing.rows { return false; }
        start += timing.duration_beats() * at.pass as f64;
        let beat = start + timing.row_start(at.row) / timing.rate.rows_per_beat();
        self.evaluator.reset_transport();
        self.evaluator.clock.anchor_beat = beat;
        self.evaluator.cycle_start_beat = beat;
        self.queued = None;
        self.section = None;
        self.select(id, Some(at.entry), start);
        self.chain_pass = at.pass as u8 + 1;
        self.previous_plays = at.pass as u32;
        self.seek_edge = Some(if carry {
            crate::process::Edge::Carry
        } else { crate::process::Edge::Restart });
        true
    }

    pub fn release_section(&mut self) {
        self.section = None;
    }

    fn select(&mut self, pattern: usize, entry: Option<usize>, beat: f64) {
        self.evaluator.active_pattern = pattern;
        self.chain_entry = entry;
        self.chain_pass = u8::from(entry.is_some());
        self.pattern_start_beat = beat;
        self.timing = None;
        self.seek_edge = None;
        self.previous_plays = 0;
        self.needs_retrigger = true;
    }

    pub fn reset_transport(&mut self, pattern_count: usize) {
        let (pattern, entry) = self
            .chain_entry
            .and_then(|_| self.resolve(LaunchTarget::Chain, pattern_count))
            .unwrap_or((self.evaluator.active_pattern, None));
        self.section = None;
        self.evaluator.reset_transport();
        self.queued = None;
        self.select(pattern, entry, 0.0);
    }

    /// Start a fresh pattern audition at the grid row's scheduled time.
    pub fn start_pattern_at_row(&mut self, patterns: &[Pattern], index: usize, row: usize) {
        let Some(pattern) = patterns.get(index) else {
            return;
        };
        let timing = pattern.timing();
        let beat = timing.row_start(row.min(timing.rows - 1)) / timing.rate.rows_per_beat();
        self.section = None;
        self.evaluator.reset_transport();
        self.evaluator.clock.anchor_beat = beat;
        self.evaluator.cycle_start_beat = beat;
        self.evaluator.playing = true;
        self.queued = None;
        self.select(index, None, 0.0);
    }

    fn next_pattern(&mut self, pattern_count: usize) -> (usize, Option<usize>, u8) {
        if let Some(target) = self.queued.take() {
            if let Some(resolved) = self.resolve(target, pattern_count) {
                return (resolved.0, resolved.1, u8::from(resolved.1.is_some()));
            }
        }
        let entries = self.chain.as_slice();
        if let Some(entry) = self.chain_entry.filter(|_| !entries.is_empty()) {
            if let Some(settings) = self.chain.entry_overrides(entry) {
                if self.chain_pass < settings.repeats && usize::from(entries[entry]) < pattern_count {
                    return (usize::from(entries[entry]), Some(entry), self.chain_pass + 1);
                }
            }
            let next = if let Some((first, last)) = self.section {
                if entry == usize::from(last) { usize::from(first) } else { entry + 1 }
            } else if entry < entries.len() {
                (entry + 1) % entries.len()
            } else {
                0
            };
            let pattern = usize::from(entries[next]);
            if pattern < pattern_count {
                return (pattern, Some(next), 1);
            }
        }
        (self.evaluator.active_pattern, None, 0)
    }

    /// Returns the CV frame and whether the instrument rack should retrigger held gates.
    pub fn step_sample(&mut self, patterns: &[Pattern]) -> (CvFrame, bool) {
        self.step_sample_with(patterns, |settings, _| settings)
    }

    /// Resolve time-varying overrides after choosing the pass and before evaluating notes.
    pub fn step_sample_with(&mut self, patterns: &[Pattern], resolve: impl FnOnce(ChainOverrides, f64) -> ChainOverrides) -> (CvFrame, bool) {
        let Some(mut pattern) = patterns.get(self.evaluator.active_pattern) else {
            return (CvFrame::default(), false);
        };
        let beat = self.evaluator.take_sample();
        let mut timing = self.timing.unwrap_or_else(|| pattern.timing());
        if self.evaluator.playing && beat.is_finite() {
            loop {
                let boundary = self.pattern_start_beat + timing.duration_beats();
                if beat < boundary || boundary <= self.pattern_start_beat {
                    break;
                }
                let (next, entry, pass) = self.next_pattern(patterns.len());
                self.previous_plays = if next == self.evaluator.active_pattern {
                    self.previous_plays.wrapping_add(1)
                } else {
                    0
                }
                ;
                self.evaluator.active_pattern = next;
                self.chain_entry = entry;
                self.chain_pass = pass;
                // Advance by the musical duration, keeping sub-sample overshoot out of the anchor.
                self.pattern_start_beat = boundary;
                self.needs_retrigger = true;
                pattern = &patterns[next];
                timing = pattern.timing();
            }
            self.timing = Some(timing);
        }
        let retrigger = self.evaluator.playing && core::mem::take(&mut self.needs_retrigger);
        if retrigger {
            self.evaluator.last_pulse = [None; crate::NUM_LANES];
            self.evaluator.last_note_on = [None; crate::NUM_LANES];
        }
        let overrides = self.chain_entry.and_then(|index| self.chain.entry_overrides(index)).unwrap_or_default();
        let overrides = resolve(overrides, (beat - self.pattern_start_beat) / timing.duration_beats());
        let mut cv = self.evaluator.evaluate_sample(
            patterns,
            pattern,
            timing,
            beat,
            self.pattern_start_beat,
            self.previous_plays,
            overrides,
            self.chain_pass,
        );
        if self.chain_entry.is_some() {
            cv.processes.clips = overrides.processes;
            if retrigger {
                cv.processes.edge = self.seek_edge.take().unwrap_or(if self.chain_pass == 1 {
                    crate::process::Edge::Enter
                } else { crate::process::Edge::None });
            }
            cv.scene = overrides.scene;
            let local = (beat - self.pattern_start_beat) / timing.duration_beats();
            cv.scene_phase = ((f64::from(self.chain_pass.saturating_sub(1)) + local)
                / f64::from(overrides.repeats)).clamp(0.0, 1.0) as f32;
        }
        (cv, retrigger)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AutomationRow, NoteCell, PlaybackRate};

    fn groove_player() -> SongPlayer {
        let mut player = SongPlayer::new(EngineConfig {
            bpm: 60.0,
            sample_rate: 192.0,
            ..EngineConfig::default()
        });
        player.evaluator.playing = true;
        player
    }

    #[test]
    fn audition_seeks_to_the_swung_row_and_leaves_the_chain() {
        let mut pattern = Pattern {
            length: 5,
            rate: PlaybackRate::TwoX,
            swing: 0.75,
            ..Pattern::default()
        };
        pattern.lanes[0][3].active = true;
        pattern.automation[3].byte_override = true;
        pattern.automation[3].byte_word = 0;
        let patterns = [pattern, Pattern::default()];
        let mut player = groove_player();
        let mut chain = PatternChain::default();
        chain.push(1);
        player.set_chain(chain);
        player.evaluator.playing = false;
        player.launch(LaunchTarget::Chain, patterns.len());
        player.evaluator.playing = true;
        player.launch(LaunchTarget::Pattern(1), patterns.len());
        assert_eq!(player.status().chain_entry, Some(0));
        assert_eq!(player.status().queued, Some(LaunchTarget::Pattern(1)));

        player.start_pattern_at_row(&patterns, 0, 3);
        let (cv, retrigger) = player.step_sample(&patterns);
        assert!(retrigger && cv.gate_v[0] > 0.0 && cv.reset_v > 0.0);
        assert_eq!((cv.beat, cv.row), (3.5 / 8.0, 3));
        assert_eq!(cv.bytebus_v[0], 0.0);
        assert_eq!(player.status(), SongStatus::default());

        let position = player.cursor_position(&patterns);
        player.evaluator.playing = false;
        assert_eq!(player.step_sample(&patterns).0.gate_v[0], 0.0);
        assert_eq!(player.cursor_position(&patterns), position);
        player.evaluator.playing = true;
        let resumed = player.step_sample(&patterns).0;
        assert_eq!((resumed.beat, resumed.row), position);
        for _ in 0..40 {
            player.step_sample(&patterns);
        }
        assert_eq!(player.status(), SongStatus::default());
        assert_eq!(chain.as_slice(), &[1]);
    }

    #[test]
    fn swing_delays_odd_rows_and_keeps_an_odd_length_pattern_in_time() {
        let mut pattern = Pattern {
            length: 5,
            swing: 0.75,
            ..Pattern::default()
        };
        pattern.lanes[0][..5].fill(NoteCell {
            active: true,
            ..NoteCell::default()
        });
        pattern.automation[1].byte_word = 0x80;
        assert_eq!(pattern.duration_beats(), 1.25);
        let mut player = groove_player();
        let mut was_high = false;
        let mut hits = [usize::MAX; 6];
        let mut hit = 0;
        for sample in 0..=240 {
            let (cv, _) = player.step_sample(core::slice::from_ref(&pattern));
            let high = cv.gate_v[0] > 0.0;
            if high && !was_high {
                hits[hit] = sample;
                hit += 1;
            }
            if sample == 48 {
                assert_eq!(cv.row, 0);
                assert_eq!(cv.bytebus_v[7], 0.0);
            }
            if sample == 72 {
                assert_eq!(cv.row, 1);
                assert_eq!(cv.bytebus_v[7], 10.0);
            }
            was_high = high;
        }
        assert_eq!(hits, [0, 72, 96, 168, 192, 240]);
    }

    #[test]
    fn adjacent_full_gate_steps_have_separate_attacks_at_the_swung_onsets() {
        let mut pattern = Pattern {
            length: 3,
            swing: 0.75,
            ..Pattern::default()
        };
        let note = NoteCell {
            active: true,
            midi: 60,
            gate_fraction: 1.0,
            ..NoteCell::default()
        };
        pattern.lanes[0][..3].fill(note);
        pattern.lanes[0][1].velocity = 73;
        pattern.lanes[1][0] = note;
        pattern.lanes[1][1] = NoteCell {
            probability: 0,
            ..note
        };
        pattern.lanes[1][2] = note;
        for enabled in [false, true] {
            let mut player = groove_player();
            player.evaluator.set_retrigger_held_notes(enabled);
            for sample in 0..=144 {
                let (cv, boundary) = player.step_sample(core::slice::from_ref(&pattern));
                assert_eq!(cv.gate_v[0], 10.0);
                let other_gate = if (72..96).contains(&sample) { 0.0 } else { 10.0 };
                assert_eq!(cv.gate_v[1], other_gate);
                assert_eq!(
                    cv.retrigger_mask,
                    u8::from(enabled && matches!(sample, 72 | 96)),
                );
                assert_eq!(boundary, matches!(sample, 0 | 144));
                if sample == 72 {
                    assert_eq!(cv.velocity_v[0], 73.0 / 127.0 * 10.0);
                }
            }
        }
    }

    #[test]
    fn full_gate_ratchets_have_separate_edges_and_even_onsets() {
        let mut pattern = Pattern {
            length: 1,
            ..Pattern::default()
        };
        for count in 1..=4 {
            pattern.lanes[0][0] = NoteCell {
                active: true,
                gate_fraction: 1.0,
                retrig: count,
                ..NoteCell::default()
            };
            let mut player = groove_player();
            let mut was_high = false;
            let mut hits = 0;
            for sample in 0..48 {
                let (cv, _) = player.step_sample(core::slice::from_ref(&pattern));
                let high = cv.gate_v[0] > 0.0;
                if high && !was_high {
                    assert_eq!(sample, hits * 48 / usize::from(count));
                    assert_eq!(cv.retrigger_mask, u8::from(count > 1));
                    hits += 1;
                } else {
                    assert_eq!(cv.retrigger_mask, 0);
                }
                was_high = high;
            }
            assert_eq!(hits, usize::from(count));
        }
    }

    #[test]
    fn nudged_hits_cross_rows_but_stay_inside_the_pattern() {
        let mut pattern = Pattern {
            length: 4,
            swing: 0.75,
            ..Pattern::default()
        };
        for (lane, row, offset) in [(0, 0, -24), (1, 2, -24), (2, 1, 24), (3, 3, 24)] {
            pattern.lanes[lane][row] = NoteCell {
                active: true,
                micro_offset: offset,
                gate_fraction: 1.0,
                ..NoteCell::default()
            };
        }
        pattern.lanes[3][3].retrig = 4;
        // These two hits trade order. The first one must stay released
        // once the later onset has taken over the lane.
        pattern.lanes[4][1] = NoteCell {
            active: true,
            midi: 72,
            micro_offset: 24,
            gate_fraction: 1.0,
            ..NoteCell::default()
        };
        pattern.lanes[4][2] = NoteCell {
            active: true,
            midi: 48,
            micro_offset: -6,
            gate_fraction: 1.0,
            ..NoteCell::default()
        };
        let mut player = groove_player();
        let mut first = [None; 4];
        let mut last_lane_hits = 0;
        for sample in 0..192 {
            let (cv, _) = player.step_sample(core::slice::from_ref(&pattern));
            for (lane, onset) in first.iter_mut().enumerate() {
                if cv.retrigger_mask & (1 << lane) != 0 {
                    onset.get_or_insert((sample, cv.row));
                }
            }
            last_lane_hits += usize::from(cv.retrigger_mask & 8 != 0);
            match sample {
                90 => assert_eq!((cv.pitch_v[4], cv.gate_v[4]), (-1.0, 10.0)),
                96 => assert_eq!((cv.pitch_v[4], cv.gate_v[4]), (1.0, 10.0)),
                120.. => assert_eq!((cv.pitch_v[4], cv.gate_v[4]), (1.0, 0.0)),
                _ => {}
            }
        }
        assert_eq!(first[..3], [Some((0, 0)), Some((72, 1)), Some((96, 2))]);
        assert!(matches!(first[3], Some((184..=185, 3))));
        assert_eq!(last_lane_hits, 4);
        let (cv, _) = player.step_sample(&[pattern]);
        assert_eq!(cv.row, 0);
        assert_eq!(cv.gate_v[3], 0.0);
    }

    #[test]
    fn queued_launch_changes_audio_and_automation_on_first_sample_of_incoming_row_zero() {
        let first = Pattern::default();
        let mut second = Pattern {
            rate: PlaybackRate::Half,
            ..Pattern::default()
        };
        second.lanes[0][0] = NoteCell {
            active: true,
            midi: 72,
            ..NoteCell::default()
        };
        second.automation[0] = AutomationRow {
            z: 0.75,
            ..AutomationRow::default()
        };
        let patterns = [first, second];
        let mut song = SongPlayer::new(EngineConfig {
            bpm: 120.0,
            sample_rate: 100.0,
            ..EngineConfig::default()
        });
        song.evaluator.playing = true;
        song.step_sample(&patterns);
        song.launch(LaunchTarget::Pattern(1), patterns.len());
        for _ in 1..800 {
            song.step_sample(&patterns);
        }
        assert_eq!(song.status().pattern, 0);
        let (cv, retrigger) = song.step_sample(&patterns);
        assert!(retrigger);
        assert_eq!(song.status().pattern, 1);
        assert_eq!(song.status().queued, None);
        assert_eq!(
            (cv.beat, cv.row, cv.pitch_v[0], cv.gate_v[0], cv.z_v),
            (16.0, 0, 1.0, 10.0, 7.5)
        );
        assert_eq!((cv.clock_v, cv.reset_v), (10.0, 0.0));
    }

    #[test]
    fn active_pattern_rate_edit_updates_cached_timing_without_resetting_clock() {
        let mut patterns = [Pattern::default()];
        let mut song = SongPlayer::new(EngineConfig {
            bpm: 120.0,
            sample_rate: 100.0,
            ..EngineConfig::default()
        });
        song.evaluator.playing = true;
        for _ in 0..100 {
            song.step_sample(&patterns);
        }
        song.evaluator.playing = false;
        patterns[0].rate = PlaybackRate::TwoX;
        song.invalidate_pattern_timing(0);
        song.evaluator.playing = true;

        for _ in 100..400 {
            let (_, retrigger) = song.step_sample(&patterns);
            assert!(!retrigger);
        }
        let (cv, retrigger) = song.step_sample(&patterns);
        assert!(retrigger);
        assert_eq!((cv.beat, cv.row), (8.0, 0));
    }

    #[test]
    fn mixed_rate_chain_uses_ideal_boundaries_through_a_tempo_change() {
        let patterns = [
            Pattern {
                length: 3,
                rate: PlaybackRate::TwoX,
                ..Pattern::default()
            },
            Pattern {
                length: 5,
                rate: PlaybackRate::FourX,
                ..Pattern::default()
            },
        ];
        let mut chain = PatternChain::default();
        for pattern in [0, 1, 1] {
            assert!(chain.push(pattern));
        }
        let mut song = SongPlayer::new(EngineConfig {
            bpm: 120.0,
            sample_rate: 997.0,
            ..EngineConfig::default()
        });
        song.set_chain(chain);
        song.launch(LaunchTarget::Chain, patterns.len());
        song.evaluator.playing = true;
        let mut boundary = 0.0;
        let mut entry = 0;
        let mut boundaries_seen = 0;
        let mut previous_beat = -1.0;
        for sample in 0..15_000 {
            let beat = if sample < 1000 {
                sample as f64 * 2.0 / 997.0
            } else {
                1000.0 * 2.0 / 997.0 + (sample - 1000) as f64 * 1.5 / 997.0
            };
            if sample == 1000 {
                song.evaluator.config.bpm = 90.0;
            }
            let (cv, started) = song.step_sample(&patterns);
            assert!((cv.beat - beat).abs() < 1e-11);
            if beat >= boundary && previous_beat < boundary {
                assert!(started, "missed boundary {boundary} at sample {sample}");
                assert_eq!(song.status().chain_entry, Some(entry));
                assert_eq!(cv.row, 0);
                boundary += patterns[usize::from(chain.as_slice()[entry])]
                    .timing()
                    .duration_beats();
                entry = (entry + 1) % chain.as_slice().len();
                boundaries_seen += 1;
            } else {
                assert!(!started);
            }
            previous_beat = beat;
        }
        assert!(boundaries_seen > 60);
    }

    #[test]
    fn pattern_chain_push_pop_respects_capacity_and_order() {
        let mut chain = PatternChain::default();
        assert!(chain.as_slice().is_empty());
        assert_eq!(chain.pop(), None);
        for i in 0..MAX_CHAIN_ENTRIES {
            assert!(chain.push(i as u8));
        }
        assert!(!chain.push(0));
        assert_eq!(chain.as_slice().len(), MAX_CHAIN_ENTRIES);
        for i in (0..MAX_CHAIN_ENTRIES).rev() {
            assert_eq!(chain.pop(), Some(i as u8));
        }
        assert!(chain.as_slice().is_empty());
        assert_eq!(chain.pop(), None);
    }

    #[test]
    fn pattern_chain_default_is_empty() {
        let chain = PatternChain::default();
        assert!(chain.as_slice().is_empty());
    }

    #[test]
    fn launch_with_out_of_range_pattern_is_a_no_op() {
        let patterns = [Pattern::default()];
        let mut song = SongPlayer::new(EngineConfig::default());
        let before = song.status();
        song.launch(LaunchTarget::Pattern(5), patterns.len());
        assert_eq!(song.status(), before);
    }

    #[test]
    fn launch_with_out_of_range_chain_is_a_no_op() {
        let patterns = [Pattern::default()];
        let mut song = SongPlayer::new(EngineConfig::default());
        song.set_chain(PatternChain::default());
        song.launch(LaunchTarget::Chain, patterns.len());
        assert_eq!(song.status().chain_entry, None);
        assert_eq!(song.status().queued, None);
    }

    #[test]
    fn set_empty_chain_clears_queued_chain_target() {
        let patterns = [Pattern::default()];
        let mut song = SongPlayer::new(EngineConfig::default());
        song.evaluator.playing = true;
        let mut chain = PatternChain::default();
        assert!(chain.push(0));
        song.set_chain(chain);
        song.launch(LaunchTarget::Chain, patterns.len());
        assert_eq!(song.status().queued, Some(LaunchTarget::Chain));
        song.set_chain(PatternChain::default());
        assert_eq!(song.status().queued, None);
        assert_eq!(song.status().chain_entry, None);
    }

    #[test]
    fn step_sample_with_empty_patterns_returns_default_frame() {
        let mut song = SongPlayer::new(EngineConfig::default());
        song.evaluator.playing = true;
        let (cv, retrigger) = song.step_sample(&[]);
        assert!(!retrigger);
        assert_eq!(cv.beat, 0.0);
        assert_eq!(cv.row, 0);
    }

    #[test]
    fn cursor_position_without_patterns_reports_zero_row() {
        let mut song = SongPlayer::new(EngineConfig::default());
        song.evaluator.playing = true;
        let patterns: [Pattern; 0] = [];
        let (beat, row) = song.cursor_position(&patterns);
        assert!(beat.is_finite());
        assert_eq!(row, 0);
    }

    #[test]
    fn process_seek_resolves_swung_row_and_only_enters_once_across_passes() {
        use crate::process::{Address, Clip, Edge, Sweep};
        let bank = [Pattern { length: 4, swing: 0.625, ..Default::default() }];
        let mut chain = PatternChain::default();
        let mut entry = ChainOverrides { repeats: 2, ..Default::default() };
        entry.processes.kinetic = Some(Clip { node: 7, seed: 45, sweep: Sweep::Drive, to: 100, ..Default::default() });
        assert!(chain.push_with_overrides(0, entry));
        assert!(chain.push_with_overrides(0, entry));
        entry.processes.kinetic.as_mut().unwrap().sweep = Sweep::Reach;
        assert!(!chain.push_with_overrides(0, entry));
        let mut song = groove_player();
        song.evaluator.playing = false;
        song.set_chain(chain);
        let at = Address { entry: 1, pass: 1, row: 1 };
        assert!(!song.seek_song(&bank, Address { row: 4, ..at }, false));
        assert!(!song.seek_song(&bank, Address { pass: 2, ..at }, false));
        assert!(song.seek_song(&bank, at, false));
        assert_eq!(song.step_sample(&bank).0.processes.edge, Edge::None);
        song.evaluator.playing = true;
        let cv = song.step_sample(&bank).0;
        assert_eq!((cv.row, cv.beat, song.status().chain_pass), (1, 3.3125, 2));
        assert_eq!(cv.processes.edge, Edge::Restart);
        assert_eq!(cv.scene_phase, 0.65625);
        assert_eq!(cv.processes.clips.kinetic.unwrap().value(cv.scene_phase), 0.65625);
        assert_eq!(song.step_sample(&bank).0.processes.edge, Edge::None);
        assert!(!song.seek_song(&bank, at, true));
        song.evaluator.playing = false;
        assert!(song.seek_song(&bank, at, true));
        song.evaluator.playing = true;
        assert_eq!(song.step_sample(&bank).0.processes.edge, Edge::Carry);
        song.reset_transport(1);
        for sample in 0..=384 {
            let edge = song.step_sample(&bank).0.processes.edge;
            assert_eq!(edge, if sample % 384 == 0 { Edge::Enter } else { Edge::None });
        }
    }

    #[test]
    fn section_audition_preserves_addresses_repeats_and_release() {
        let bank = [Pattern { length: 1, ..Default::default() }];
        let mut chain = PatternChain::default();
        for scene in 1..=4 {
            assert!(chain.push_with_overrides(0, ChainOverrides {
                scene, repeats: if scene == 2 { 2 } else { 1 }, ..Default::default()
            }));
        }
        let mut song = groove_player();
        song.evaluator.playing = false;
        song.set_chain(chain);
        assert!(!song.cue_entry(2, Some(1), 1));
        assert!(!song.cue_entry(0, Some(4), 1));
        assert!(!song.cue_entry(1, None, 0));
        assert!(song.cue_entry(1, Some(2), 1));
        song.evaluator.playing = true;
        assert!(!song.cue_entry(0, None, 1));
        for (n, (entry, pass)) in [(1,1), (1,2), (2,1), (1,1), (1,2), (2,1), (3,1), (0,1)].into_iter().enumerate() {
            if n == 4 { song.release_section(); }
            assert!(song.step_sample(&bank).1);
            assert_eq!(song.status().chain_entry, Some(entry));
            assert_eq!(song.status().chain_pass, pass);
            for _ in 1..48 { song.step_sample(&bank); }
        }
        song.evaluator.playing = false;
        assert!(song.cue_entry(3, None, 1));
        assert_eq!(song.status().chain_entry, Some(3));
        assert!(song.cue_entry(2, Some(2), 1));
        song.launch(LaunchTarget::Chain, 1);
        assert_eq!(song.status().section, None);
        assert_eq!(song.status().chain_entry, Some(0));
    }

    #[test]
    fn passes_fill_on_schedule_and_restart_at_each_entry() {
        use crate::FillCondition::*;
        let mut pattern = Pattern { length: 1, ..Pattern::default() };
        for (lane, fill) in [Always, WhenFill, WhenNoFill].into_iter().enumerate() {
            pattern.lanes[lane][0] = NoteCell { active: true, fill, ..Default::default() };
        }
        let bank = [pattern];
        let mut chain = PatternChain::default();
        let first = ChainOverrides { repeats: 5, fill_last: true, fill_every: 2, ..Default::default() };
        assert!(chain.push_with_overrides(0, first));
        assert!(chain.push_with_overrides(0, ChainOverrides { repeats: 2, ..Default::default() }));
        let mut song = groove_player();
        song.evaluator.playing = false;
        song.set_chain(chain);
        song.launch(LaunchTarget::Chain, 1);
        song.evaluator.playing = true;
        for n in 0..14 {
            let (cv, boundary) = song.step_sample(&bank);
            let slot = n % 7;
            let fill = matches!(slot, 1 | 3 | 4);
            let status = song.status();
            assert!(boundary);
            assert_eq!(status.chain_entry, Some(usize::from(slot >= 5)));
            assert_eq!(status.chain_pass, if slot < 5 { slot + 1 } else { slot - 4 });
            assert_eq!(status.auto_fill, fill);
            assert!(!song.evaluator.fill_active);
            assert!(cv.gate_v[0] > 0.);
            assert_eq!(cv.gate_v[1] > 0., fill);
            assert_eq!(cv.gate_v[2] > 0., !fill);
            for _ in 1..48 { assert!(!song.step_sample(&bank).1); }
        }
    }

    #[test]
    fn manual_fill_queue_and_reset_are_independent_of_entry_passes() {
        let mut pattern = Pattern { length: 1, ..Default::default() };
        pattern.lanes[0][0] = NoteCell { active: true, fill: crate::FillCondition::WhenFill, ..Default::default() };
        let bank = [pattern];
        let mut chain = PatternChain::default();
        assert!(chain.push_with_overrides(0, ChainOverrides { repeats: 4, fill_last: true, ..Default::default() }));
        let mut song = groove_player();
        song.evaluator.playing = false;
        song.set_chain(chain);
        song.launch(LaunchTarget::Chain, 1);
        song.evaluator.playing = true;
        song.evaluator.fill_active = true;
        assert!(song.step_sample(&bank).0.gate_v[0] > 0.);
        assert!(!song.status().auto_fill);
        song.evaluator.fill_active = false;
        for _ in 1..=48 { song.step_sample(&bank); }
        assert_eq!(song.status().chain_pass, 2);
        song.reset_transport(1);
        assert_eq!(song.status().chain_pass, 1);
        song.evaluator.playing = true;
        assert_eq!(song.step_sample(&bank).0.gate_v[0], 0.);
        song.launch(LaunchTarget::Pattern(0), 1);
        for _ in 1..=48 { song.step_sample(&bank); }
        assert_eq!(song.status().chain_entry, None);
        assert_eq!(song.status().chain_pass, 0);
    }

    #[test]
    fn bounded_repeat_programs_preserve_the_chain_capacity() {
        let mut chain = PatternChain::default();
        for (repeats, fill_every) in [(0, 0), (17, 0), (2, 3)] {
            assert!(!chain.push_with_overrides(0, ChainOverrides { repeats, fill_every, ..Default::default() }));
        }
        for i in 0..MAX_CHAIN_ENTRIES {
            assert!(chain.push_with_overrides(i as u8, ChainOverrides {
                repeats: MAX_PASSES, fill_every: 4, fill_last: true, ..Default::default()
            }));
        }
        assert_eq!(chain.as_slice().len(), 64);
        assert_eq!(chain.passes().count(), 1024);
        assert_eq!(chain.passes().filter(|(_, s, n)| s.fills(*n)).count(), 256);
    }
}
