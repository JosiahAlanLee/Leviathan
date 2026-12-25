//! Colonies: cells that decide.
//!
//! At every step each cell walks down one small tree of questions and does what it
//! finds at the end. Nothing else directs them. A whole life is worked out once from
//! its settings and seed, and packed into a picture of numbers that a shader reads, so
//! any moment of it can be drawn on its own, forwards or backwards.
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// Decisions in a life. The first picture is step 0, before any.
pub const STEPS: usize = 160;
pub const MAX_CELLS: usize = 260;
/// Squares the picture is divided into, each knowing the cells that may show in it.
pub const TILES: [usize; 2] = [48, 27];
/// Cells a square can list.
pub const LISTED: usize = 16;
pub const WIDTH: usize = TILES[0] * TILES[1] * LISTED / 4;
pub const HALF_WIDTH: f32 = 8.0 / 9.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum World {
    #[default]
    /// Leaf skin: cells divide, some become pores, and drought kills.
    Skin,
    /// Frogspawn: eggs develop and hatch, and mould spreads by touch.
    Spawn,
    /// Coral: tips reach for light and fork, and heat bleaches.
    Reef,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sense {
    /// A new number for each cell each time.
    Chance,
    /// Share of a whole life since the cell was born.
    Age,
    /// 1 is full grown.
    Size,
    /// Development, for eggs.
    Stage,
    /// Cells touching it.
    Crowd,
    /// Touching cells of a kind.
    Near(u8),
    /// 1 if it is of a kind.
    Is(u8),
    /// 0 at the bottom, 1 at the top.
    Height,
    /// 1 with nothing overhead.
    Light,
    /// Share of the colony's cells not used yet.
    Room,
    /// Drought, mould or heat: the same for every cell.
    Weather,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Rest,
    Grow,
    Divide,
    Develop,
    Hatch,
    Extend,
    Fork,
    Bud,
    Become(u8),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rule {
    Do(Action),
    /// Whether a sense is above a value in thousandths, then what to do if so and if not.
    Ask(Sense, u32, Box<Rule>, Box<Rule>),
}

fn act(action: Action) -> Box<Rule> { Box::new(Rule::Do(action)) }
fn ask(sense: Sense, over: u32, yes: Box<Rule>, no: Box<Rule>) -> Box<Rule> { Box::new(Rule::Ask(sense, over, yes, no)) }

impl World {
    /// Names of its kinds of cell, in order.
    pub fn kinds(self) -> &'static [&'static str] {
        match self {
            World::Skin => &["cell", "pore", "dead"],
            World::Spawn => &["egg", "spoiled", "tadpole", "husk"],
            World::Reef => &["polyp", "tip", "bleached", "algae"],
        }
    }

    pub fn weather(self) -> &'static str {
        match self { World::Skin => "drought", World::Spawn => "mould", World::Reef => "heat" }
    }

    pub fn actions(self) -> &'static [Action] {
        match self {
            World::Skin => &[Action::Rest, Action::Grow, Action::Divide],
            World::Spawn => &[Action::Rest, Action::Develop, Action::Hatch],
            World::Reef => &[Action::Rest, Action::Grow, Action::Extend, Action::Fork, Action::Bud],
        }
    }

    /// What the cells do unless told otherwise.
    pub fn rules(self) -> Rule {
        use Action::*;
        use Sense::*;
        *match self {
            World::Skin => ask(Is(2), 500, act(Rest),
                ask(Weather, 500, ask(Chance, 985, act(Become(2)), act(Rest)),
                    ask(Size, 990,
                        ask(Is(1), 500, act(Rest),
                            ask(Room, 30,
                                ask(Near(1), 0, act(Divide),
                                    ask(Chance, 780, act(Become(1)), act(Divide))),
                                act(Rest))),
                        act(Grow)))),
            World::Spawn => ask(Is(0), 500,
                ask(Near(1), 0,
                    ask(Chance, 988, act(Become(1)), act(Develop)),
                    ask(Weather, 500,
                        ask(Chance, 992, act(Become(1)), act(Develop)),
                        ask(Stage, 990, act(Hatch), act(Develop)))),
                act(Rest)),
            World::Reef => ask(Is(3), 500, act(Rest),
                ask(Is(2), 500,
                    ask(Weather, 300, act(Rest),
                        ask(Chance, 975, act(Become(3)), ask(Chance, 950, act(Become(0)), act(Rest)))),
                    ask(Weather, 600, ask(Chance, 930, act(Become(2)), act(Rest)),
                        ask(Size, 990,
                            ask(Is(1), 500,
                                ask(Light, 500,
                                    ask(Chance, 880, act(Fork), act(Extend)),
                                    act(Rest)),
                                ask(Chance, 998, act(Bud), act(Rest))),
                            act(Grow))))),
        }
    }

    fn radius(self) -> f32 {
        match self { World::Skin => 0.062, World::Spawn => 0.088, World::Reef => 0.031 }
    }
}

impl Rule {
    /// Questions and actions in the whole tree.
    pub fn len(&self) -> usize {
        match self { Rule::Do(_) => 1, Rule::Ask(_, _, yes, no) => 1 + yes.len() + no.len() }
    }

    pub fn depth(&self) -> usize {
        match self { Rule::Do(_) => 1, Rule::Ask(_, _, yes, no) => 1 + yes.depth().max(no.depth()) }
    }

    /// Whether every question and action makes sense in this world.
    pub fn fits(&self, world: World) -> bool {
        let known = |kind: u8| usize::from(kind) < world.kinds().len();
        match self {
            Rule::Do(Action::Become(kind)) => known(*kind),
            Rule::Do(action) => world.actions().contains(action),
            Rule::Ask(sense, _, yes, no) => {
                !matches!(sense, Sense::Near(k) | Sense::Is(k) if !known(*k)) && yes.fits(world) && no.fits(world)
            }
        }
    }
}

/// When the weather turns, as shares of the life.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spell {
    pub strength: f32,
    pub from: f32,
    pub until: f32,
}

impl Spell {
    pub fn at(self, step: usize) -> f32 {
        let t = step as f32 / STEPS as f32;
        let ease = |x: f32| x.clamp(0.0, 1.0);
        self.strength * ease((t - self.from) / 0.04 + 0.5).min(ease((self.until - t) / 0.04 + 0.5))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Event {
    /// A cell divided, or a branch grew by one.
    Born,
    Forked,
    Hatched,
    /// A cell became another kind.
    Became(u8),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Happening {
    pub step: usize,
    pub event: Event,
    pub at: [f32; 2],
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    at: [f32; 2],
    size: f32,
    kind: u8,
    was: u8,
    stage: f32,
    glow: f32,
    angle: f32,
    /// A number that daughters inherit.
    line: f32,
    born: usize,
    /// Whether something grows on from it.
    built_on: bool,
    here: bool,
}

pub struct Life {
    pub world: World,
    /// One row of cells for each step. A cell that isn't born yet is marked absent.
    steps: Vec<Vec<Cell>>,
    pub events: Vec<Happening>,
    /// Cells of each kind at each step.
    pub counts: Vec<[u16; 4]>,
}

struct Random(u64);
impl Random {
    fn next(&mut self) -> f32 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
    fn about(&mut self) -> f32 { self.next() * 2.0 - 1.0 }
}

fn apart(a: [f32; 2], b: [f32; 2]) -> f32 { (a[0] - b[0]).hypot(a[1] - b[1]) }

impl Cell {
    fn radius(&self, world: World) -> f32 { world.radius() * self.size.max(0.0).sqrt() }
    /// Tadpoles swim over the rest.
    fn solid(&self, world: World) -> bool { !(world == World::Spawn && self.kind == 2) }
}

/// Press overlapping cells apart, inside the picture.
fn settle(world: World, cells: &mut [Cell], rounds: usize) {
    let bounds = [HALF_WIDTH - 0.01, 0.49];
    for _ in 0..rounds {
        for i in 0..cells.len() {
            if !cells[i].solid(world) { continue; }
            for j in 0..i {
                if !cells[j].solid(world) { continue; }
                let want = 0.88 * (cells[i].radius(world) + cells[j].radius(world));
                let way = [cells[i].at[0] - cells[j].at[0], cells[i].at[1] - cells[j].at[1]];
                if way[0].abs() >= want || way[1].abs() >= want { continue; }
                let far = way[0].hypot(way[1]).max(1e-5);
                if far >= want { continue; }
                let push = 0.42 * (want - far) / far;
                for k in 0..2 {
                    cells[i].at[k] += push * way[k];
                    cells[j].at[k] -= push * way[k];
                }
            }
        }
        for cell in cells.iter_mut().filter(|c| c.solid(world)) {
            let r = 0.8 * cell.radius(world);
            for k in 0..2 { cell.at[k] = cell.at[k].clamp(r - bounds[k], bounds[k] - r); }
        }
    }
}

fn first(world: World, random: &mut Random) -> Vec<Cell> {
    let cell = |at, kind, size, random: &mut Random| Cell {
        at, size, kind, was: kind, stage: 0.0, glow: 0.0, angle: TAU * random.next(), line: random.next(), born: 0, built_on: false, here: true,
    };
    let mut cells = Vec::new();
    match world {
        World::Skin => for i in 0..5 {
            let turn = TAU * i as f32 / 5.0;
            cells.push(cell([0.05 * turn.cos(), 0.05 * turn.sin()], 0, 0.6 + 0.4 * random.next(), random));
        },
        World::Spawn => for i in 0..46 {
            // A sunflower's spiral, stretched to the picture.
            let far = ((i as f32 + 0.5) / 46.0).sqrt();
            let turn = i as f32 * 2.399_963;
            let size = 0.85 + 0.3 * random.next();
            cells.push(cell([0.72 * far * turn.cos(), 0.42 * far * turn.sin()], 0, size, random));
        },
        World::Reef => for i in 0..7 {
            let x = HALF_WIDTH * (2.0 * (i as f32 + 0.5 + 0.25 * random.about()) / 7.0 - 1.0);
            let mut foot = cell([x, 0.46], 1, 1.0, random);
            foot.angle = -TAU / 4.0 + 0.15 * random.about();
            cells.push(foot);
        },
    }
    settle(world, &mut cells, 60);
    cells
}

/// Work out a whole life.
pub fn live(world: World, rules: &Rule, spell: Spell, seed: u32) -> Life {
    let mut random = Random(u64::from(seed) << 8 | 0xc0);
    let mut cells = first(world, &mut random);
    let mut steps = vec![cells.clone()];
    let mut events = Vec::new();
    for step in 1..=STEPS {
        let weather = spell.at(step);
        let before = cells.clone();
        for cell in &mut cells {
            cell.was = cell.kind;
            cell.glow *= 0.62;
        }
        for i in 0..before.len() {
            let me = before[i];
            // The crowd is only looked at when a question needs it.
            let touching = |kind: Option<u8>| before.iter().enumerate().filter(|&(j, other)| {
                j != i && kind.is_none_or(|k| other.kind == k)
                    && apart(me.at, other.at) < 1.03 * (me.radius(world) + other.radius(world))
            }).count() as f32;
            let mut rule = rules;
            let action = loop {
                match rule {
                    Rule::Do(action) => break *action,
                    Rule::Ask(sense, over, yes, no) => {
                        let value = match *sense {
                            Sense::Chance => random.next(),
                            Sense::Age => (step - me.born) as f32 / STEPS as f32,
                            Sense::Size => me.size,
                            Sense::Stage => me.stage,
                            Sense::Crowd => touching(None),
                            Sense::Near(kind) => touching(Some(kind)),
                            Sense::Is(kind) => f32::from(me.kind == kind),
                            Sense::Height => 0.5 - me.at[1],
                            Sense::Light => {
                                let covered = before.iter().enumerate().any(|(j, other)| {
                                    let up = me.at[1] - other.at[1];
                                    j != i && up > 0.0 && up < 0.2 && (me.at[0] - other.at[0]).abs() < me.radius(world)
                                });
                                f32::from(!covered && me.at[1] > -0.44)
                            }
                            Sense::Room => 1.0 - before.len() as f32 / MAX_CELLS as f32,
                            Sense::Weather => weather,
                        };
                        rule = if value > *over as f32 / 1000.0 { yes } else { no };
                    }
                }
            };
            let mut happened = |event, at| events.push(Happening { step, event, at });
            let room = cells.len() < MAX_CELLS;
            match action {
                Action::Rest => {}
                Action::Grow => {
                    let pace = if world == World::Reef { 0.09 } else { 0.026 };
                    cells[i].size = (me.size + pace * (1.0 + random.next())).min(1.0);
                }
                Action::Divide if room && me.size >= 0.9 => {
                    // Each new wall roughly crosses the last.
                    let axis = me.angle + TAU / 4.0 + 0.4 * random.about();
                    let reach = 0.35 * me.radius(world);
                    let half = Cell { size: 0.5 * me.size, angle: axis, glow: 1.0, ..me };
                    let offset = |s: f32| [me.at[0] + s * reach * axis.cos(), me.at[1] + s * reach * axis.sin()];
                    cells[i] = Cell { at: offset(1.0), ..half };
                    let line = (me.line + 0.06 * random.about()).rem_euclid(1.0);
                    cells.push(Cell { at: offset(-1.0), born: step, line, ..half });
                    happened(Event::Born, me.at);
                }
                Action::Develop => cells[i].stage = (me.stage + (0.7 + 0.6 * random.next()) / 95.0).min(1.0),
                Action::Hatch if world == World::Spawn && me.kind == 0 => {
                    (cells[i].kind, cells[i].glow) = (3, 1.0);
                    if room {
                        cells.push(Cell { kind: 2, was: 2, size: 0.3, born: step, glow: 0.6, ..me });
                    }
                    happened(Event::Hatched, me.at);
                }
                Action::Extend | Action::Fork | Action::Bud if !(me.built_on && action != Action::Bud) => {
                    let turns: &[f32] = match action {
                        Action::Fork => &[-0.5, 0.5],
                        Action::Bud => &[if random.next() < 0.5 { -1.0 } else { 1.0 }],
                        _ => &[0.0],
                    };
                    let mut grew = false;
                    for turn in turns {
                        // Branches wander, but lean back towards the light.
                        let upright = -TAU / 4.0;
                        let angle = upright + 0.86 * (me.angle - upright) + turn + 0.16 * random.about();
                        let far = 1.25 * me.radius(world);
                        let at = [me.at[0] + far * angle.cos(), me.at[1] + far * angle.sin()];
                        let clear = cells.iter().enumerate().all(|(j, other)| j == i || other.born == step || apart(at, other.at) > 1.5 * me.radius(world));
                        if clear && cells.len() < MAX_CELLS && at[0].abs() < HALF_WIDTH && at[1] > -0.47 {
                            let line = (me.line + 0.01 * random.about()).rem_euclid(1.0);
                            cells.push(Cell { at, angle, kind: 1, was: 1, size: 0.25, born: step, glow: 1.0, line, built_on: false, ..me });
                            grew = true;
                        }
                    }
                    if grew {
                        cells[i].built_on = true;
                        if me.kind == 1 { cells[i].kind = 0; }
                        happened(if action == Action::Extend { Event::Born } else { Event::Forked }, me.at);
                    }
                }
                Action::Become(kind) if kind != me.kind => {
                    (cells[i].kind, cells[i].glow) = (kind, 1.0);
                    happened(Event::Became(kind), me.at);
                }
                _ => {}
            }
        }
        match world {
            World::Skin => settle(world, &mut cells, 8),
            World::Spawn => {
                for cell in cells.iter_mut().filter(|c| c.kind == 2) {
                    cell.angle += 0.5 * random.about();
                    // Turn back at the picture's edge.
                    if cell.at[0].abs() > HALF_WIDTH - 0.08 || cell.at[1].abs() > 0.42 {
                        let home = (-cell.at[1]).atan2(-cell.at[0]);
                        cell.angle += 0.5 * (home - cell.angle).sin();
                    }
                    for (at, way) in cell.at.iter_mut().zip([cell.angle.cos(), cell.angle.sin()]) { *at += 0.014 * way; }
                }
            }
            World::Reef => {}
        }
        // A daughter starts inside its mother, where a wall appears at once.
        for i in before.len()..cells.len() {
            let child = cells[i];
            let mother = before.iter().min_by(|a, b| apart(a.at, child.at).total_cmp(&apart(b.at, child.at))).copied().unwrap_or(child);
            let nudge = if world == World::Reef { 0.0 } else { -2e-3 };
            let start = Cell {
                at: [mother.at[0] + nudge * child.angle.cos(), mother.at[1] + nudge * child.angle.sin()],
                size: if world == World::Skin { mother.size } else { 0.02 },
                glow: 0.0, here: world == World::Skin, ..child
            };
            for row in &mut steps { row.push(Cell { here: false, ..start }); }
            if let Some(cell) = steps.last_mut().and_then(|row| row.last_mut()) { *cell = Cell { here: true, ..start }; }
        }
        steps.push(cells.clone());
    }
    let counts = steps.iter().enumerate().map(|(step, row)| {
        let mut count = [0; 4];
        for cell in row.iter().filter(|c| c.here && c.born <= step) { count[usize::from(cell.kind)] += 1; }
        count
    }).collect();
    Life { world, steps, events, counts }
}

impl Life {
    #[cfg(test)]
    fn cells(&self) -> usize { self.steps[0].len() }

    /// Two layers of `WIDTH` by `STEPS + 1` texels. The first has three texels for each
    /// cell: place, then radius, kind, stage and glow, then angle, line, the kind before and
    /// whether it is there. The second lists the cells near each square between this step
    /// and the next, nearest first, with 0 for none.
    pub fn pack(&self) -> [Vec<[f32; 4]>; 2] {
        let rows = STEPS + 1;
        let mut cells = vec![[0.0; 4]; WIDTH * rows];
        let mut near = vec![[0.0; 4]; WIDTH * rows];
        // Half floats have ten bits, so a place is kept in two parts.
        let split = |v: f32| { let hi = (v * 64.0).round() / 64.0; [hi, v - hi] };
        for (step, row) in self.steps.iter().enumerate() {
            for (i, cell) in row.iter().enumerate() {
                let ([x, dx], [y, dy]) = (split(cell.at[0]), split(cell.at[1]));
                cells[step * WIDTH + 3 * i..][..3].copy_from_slice(&[
                    [x, dx, y, dy],
                    [cell.radius(self.world), cell.kind.into(), cell.stage, cell.glow],
                    [cell.angle.rem_euclid(TAU), cell.line, cell.was.into(), f32::from(cell.here)],
                ]);
            }
            for tile in 0..TILES[0] * TILES[1] {
                let found = self.near(step, tile);
                for (k, (_, i)) in found.iter().take(LISTED).enumerate() {
                    near[step * WIDTH + tile * LISTED / 4 + k / 4][k % 4] = (i + 1) as f32;
                }
            }
        }
        [cells, near]
    }

    /// Cells that may show in a square between this step and the next, nearest first.
    fn near(&self, step: usize, tile: usize) -> Vec<(f32, usize)> {
        let row = &self.steps[step];
        let next = self.steps.get(step + 1).unwrap_or(row);
        let size = 1.0 / TILES[1] as f32;
        let middle = [(tile % TILES[0]) as f32 * size + 0.5 * size - HALF_WIDTH, (tile / TILES[0]) as f32 * size + 0.5 * size - 0.5];
        // Half a square's diagonal, and a little for a rim, a tadpole's tail or branches that melt together.
        let margin = 0.71 * size + match self.world { World::Skin => 0.031, World::Spawn => 0.05, World::Reef => 0.012 };
        let mut found = Vec::new();
        for (i, (a, b)) in row.iter().zip(next).enumerate() {
            if !a.here && !b.here { continue; }
            let reach = |c: &Cell| apart(c.at, middle) - c.radius(self.world);
            let gap = reach(a).min(reach(b));
            if gap < margin { found.push((gap, i)); }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found
    }

    /// The most cells any square wants to list.
    #[cfg(test)]
    fn crowding(&self) -> usize {
        (0..=STEPS).step_by(4).flat_map(|step| (0..TILES[0] * TILES[1]).map(move |tile| (step, tile)))
            .map(|(step, tile)| self.near(step, tile).len()).max().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WORLDS: [World; 3] = [World::Skin, World::Spawn, World::Reef];
    const FAIR: Spell = Spell { strength: 0.0, from: 0.6, until: 0.8 };
    const FOUL: Spell = Spell { strength: 1.0, ..FAIR };

    fn total(life: &Life, step: usize) -> u16 { life.counts[step].iter().sum() }

    #[test]
    fn lives_repeat_and_tell_their_stories() {
        for world in WORLDS {
            let rules = world.rules();
            assert!(rules.fits(world) && rules.depth() <= 10 && rules.len() <= 40, "{world:?} {} {}", rules.depth(), rules.len());
            let fair = live(world, &rules, FAIR, 2);
            assert_eq!(fair.events, live(world, &rules, FAIR, 2).events);
            assert_ne!(fair.events, live(world, &rules, FAIR, 3).events);
            let foul = live(world, &rules, FOUL, 2);
            println!("{world:?}: {:?} -> fair {:?}, foul {:?}; halfway {:?}; crowding {}", fair.counts[0], fair.counts[STEPS], foul.counts[STEPS], fair.counts[STEPS / 2], fair.crowding());
            assert!(fair.events.windows(2).all(|w| w[0].step <= w[1].step));
            for life in [&fair, &foul] {
                assert!(life.steps.iter().flatten().all(|c| c.at.iter().chain([&c.size, &c.stage, &c.angle]).all(|v| v.is_finite())));
                assert!(life.cells() <= MAX_CELLS && life.steps.iter().all(|row| row.len() == life.cells()));
                assert!(life.crowding() <= LISTED);
            }
            match world {
                World::Skin => {
                    assert!(total(&fair, STEPS) > 150, "it fills up");
                    assert!(total(&fair, STEPS / 2) < total(&fair, STEPS) * 3 / 4, "still growing in the second half");
                    assert_eq!(fair.counts[STEPS][2], 0, "nothing dies in fair weather");
                    assert!(foul.counts[STEPS][2] > 10);
                    assert!(fair.counts[STEPS][1] > 5, "some become pores");
                }
                World::Spawn => {
                    assert_eq!(fair.counts[STEPS][1], 0, "no mould without weather");
                    assert!(fair.counts[STEPS][3] > 40, "nearly all hatch");
                    let early = live(world, &rules, Spell { from: 0.2, until: 0.3, strength: 1.0 }, 2);
                    assert!(early.counts[STEPS][1] > 5 && early.counts[STEPS][3] < fair.counts[STEPS][3]);
                }
                World::Reef => {
                    assert!(total(&fair, STEPS) > 100);
                    assert!(total(&fair, STEPS / 2) < total(&fair, STEPS) * 3 / 4, "still growing in the second half");
                    assert_eq!(fair.counts[STEPS][2] + fair.counts[STEPS][3], 0);
                    assert!(foul.counts.iter().any(|c| c[2] > 40), "heat bleaches");
                    assert!(foul.counts[STEPS][3] > 5, "and algae follow");
                }
            }
        }
    }

    #[test]
    fn rules_are_checked_against_their_world() {
        assert!(!Rule::Do(Action::Hatch).fits(World::Reef));
        assert!(!Rule::Do(Action::Become(3)).fits(World::Skin));
        assert!(!ask(Sense::Near(3), 0, act(Action::Rest), act(Action::Rest)).fits(World::Skin));
        // A colony told to rest does nothing at all.
        let life = live(World::Reef, &Rule::Do(Action::Rest), FOUL, 1);
        assert!(life.events.is_empty());
        assert_eq!(life.counts[0], life.counts[STEPS]);
    }

    #[test]
    fn a_packed_cell_keeps_its_place() {
        let life = live(World::Skin, &World::Skin.rules(), FAIR, 2);
        let [cells, _] = life.pack();
        // What a half float in the texture reads back as.
        let read = |v: f32| {
            let bytes = leviathan_gpu::half_floats(&[[v; 4]]);
            let bits = u32::from(u16::from_le_bytes([bytes[0], bytes[1]]));
            let size = if bits & 0x7fff == 0 { 0.0 } else { f32::from_bits(((bits & 0x7fff) << 13) + (112 << 23)) };
            if bits & 0x8000 != 0 { -size } else { size }
        };
        for (i, cell) in life.steps[STEPS].iter().enumerate() {
            let place = cells[STEPS * WIDTH + 3 * i];
            for k in 0..2 {
                let there = read(place[2 * k]) + read(place[2 * k + 1]);
                assert!((there - cell.at[k]).abs() < 7e-5);
            }
        }
    }
}
