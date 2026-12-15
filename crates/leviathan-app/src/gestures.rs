//! Sparse changes to performance controls in pattern-relative time.
//! One-based track references travel with chain entries through edits.
use leviathan_core::{
    morph::MorphBank, morph_compiled::CompiledMorph, CvFrame, Pattern, PatternChain, SongPlayer,
};
use serde::{Deserialize, Serialize};

pub const MAX_POINTS: usize = 65536;
pub type Bank = Vec<Vec<Point>>;
const SCALE: f64 = 1_000_000_000.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub morph: f32,
    pub pair: [u8; 2],
    pub muted: u8,
    pub fill: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub at: u32,
    pub state: State,
}

pub fn validate(bank: &Bank, chain: &PatternChain) -> Result<(), String> {
    let mut total = 0;
    let mut seen = Vec::new();
    for i in 0..chain.as_slice().len() {
        let id = chain.entry_overrides(i).unwrap().gestures as usize;
        if id == 0 {
            continue;
        }
        let Some(track) = bank.get(id - 1) else {
            return Err("Missing gesture track".into());
        };
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        total += track.len();
        if total > MAX_POINTS
            || track.first().map(|p| p.at) != Some(0)
            || track.windows(2).any(|w| w[0].at >= w[1].at)
            || track.iter().any(|p| {
                p.at >= SCALE as u32
                    || !(0.0..=1.).contains(&p.state.morph)
                    || p.state.pair.iter().any(|&x| x >= 8)
            })
        {
            return Err("Invalid or oversized performance gestures".into());
        }
    }
    Ok(())
}

// Snapshot only referenced tracks. The running session keeps previous indices
// stable so undo/redo never needs to copy motion data.
pub fn compact(bank: &Bank, chain: &mut PatternChain) -> Bank {
    let mut out = vec![];
    let mut ids = Vec::new();
    for i in 0..chain.as_slice().len() {
        let mut o = chain.entry_overrides(i).unwrap();
        if o.gestures == 0 {
            continue;
        }
        let index = ids
            .iter()
            .position(|&id| id == o.gestures)
            .unwrap_or_else(|| {
                ids.push(o.gestures);
                out.push(bank[o.gestures as usize - 1].clone());
                out.len() - 1
            });
        o.gestures = index as u32 + 1;
        chain.set_entry_overrides(i, o);
    }
    out
}

pub fn step(
    player: &mut SongPlayer,
    patterns: &[Pattern],
    bank: &Bank,
) -> (CvFrame, bool, u32, Option<State>) {
    let mut tick = 0;
    let mut motion = None;
    let (cv, start) = player.step_sample_with(patterns, |mut o, phase| {
        tick = (phase * SCALE).round().clamp(0., SCALE - 1.) as u32;
        if let Some(track) = o
            .gestures
            .checked_sub(1)
            .and_then(|id| bank.get(id as usize))
        {
            let n = track.partition_point(|p| p.at <= tick);
            if let Some(p) = track.get(n.saturating_sub(1)) {
                motion = Some(p.state);
                if p.state.fill {
                    o.fill_every = 1;
                }
            }
        }
        o
    });
    (cv, start, tick, motion)
}

pub fn pair(bank: &mut MorphBank, plan: &mut CompiledMorph, pair: [u8; 2]) {
    if [bank.active_a, bank.active_b] != pair {
        [bank.active_a, bank.active_b] = pair;
        plan.rebuild(bank);
    }
}

pub fn slew(value: &mut f32, target: f32, rate: f32) {
    let delta = target - *value;
    if delta.abs() < 1e-6 {
        *value = target;
    } else {
        *value += rate * delta;
    }
}

pub fn rate(hz: f32) -> f32 {
    1.0 - (-1.0_f32 / (0.004 * hz.max(1_000.0))).exp()
}

impl State {
    pub fn resolve(
        motion: Option<Self>,
        morph: f32,
        pair: [u8; 2],
        audible: u8,
        fill: bool,
    ) -> Self {
        let mut state = motion.unwrap_or(Self {
            morph,
            pair,
            muted: 0,
            fill: false,
        });
        state.muted |= !audible;
        state.fill |= fill;
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_core::{ChainOverrides, EngineConfig, FillCondition, LaunchTarget, NoteCell};

    #[test]
    fn gestures_fire_before_fill_notes_and_scale_with_tempo() {
        let mut pattern = Pattern {
            length: 4,
            ..Default::default()
        };
        for row in 0..4 {
            pattern.lanes[0][row] = NoteCell {
                active: true,
                midi: 60,
                velocity: 100,
                fill: FillCondition::WhenFill,
                ..Default::default()
            };
        }
        let patterns = vec![pattern];
        let mut chain = PatternChain::default();
        chain.push_with_overrides(
            0,
            ChainOverrides {
                gestures: 1,
                ..Default::default()
            },
        );
        let bank = vec![vec![
            Point::default(),
            Point {
                at: 500_000_000,
                state: State {
                    fill: true,
                    ..Default::default()
                },
            },
            Point {
                at: 750_000_000,
                state: State::default(),
            },
        ]];
        for bpm in [60., 120.] {
            let mut player = SongPlayer::new(EngineConfig {
                bpm,
                sample_rate: 4800.,
                ..Default::default()
            });
            player.set_chain(chain);
            player.launch(LaunchTarget::Chain, 1);
            player.evaluator.playing = true;
            let mut hits = vec![];
            for _ in 0..(4800. * 60. / bpm) as usize {
                let (cv, _, _, _) = step(&mut player, &patterns, &bank);
                if cv.gate_v[0] > 0. && hits.last() != Some(&cv.row) {
                    hits.push(cv.row);
                }
            }
            assert_eq!(hits, [2]);
        }
    }

    #[test]
    fn gesture_tracks_validate_and_follow_duplicated_entries() {
        let mut chain = PatternChain::default();
        let o = ChainOverrides {
            gestures: 2,
            ..Default::default()
        };
        chain.push_with_overrides(0, o);
        chain.push_with_overrides(0, o);
        let mut bank = vec![vec![Point::default()]];
        assert!(validate(&bank, &chain).is_err());
        bank.push(vec![Point::default(), Point::default()]);
        assert!(validate(&bank, &chain).is_err());
        bank[1][1].at = 200;
        bank[1][1].state.pair = [8, 0];
        assert!(validate(&bank, &chain).is_err());
        bank[1][1].state.pair = [1, 2];
        assert!(validate(&bank, &chain).is_ok());
        let saved = compact(&bank, &mut chain);
        assert_eq!(saved, [bank[1].clone()]);
        assert_eq!(chain.entry_overrides(1).unwrap().gestures, 1);
    }
}
