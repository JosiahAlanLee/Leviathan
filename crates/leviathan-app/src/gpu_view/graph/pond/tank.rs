//! A tank of iron and plankton, after Stafford Beer's 1962 pond and Gordon Pask's iron
//! threads.
//!
//! Eight coils stand in the water. Plankton steer along their field, eat dissolved iron
//! and leave it behind as silt, which creeps to the coils and buries them. A buried coil
//! grows a thread to another. When too many coils are buried the tank is stirred and the
//! iron dissolves again. Notes can drive the coils, and the tank can hear the chord its own
//! byte plays. The iron is only ever moved, never made or lost. A whole run is
//! worked out once from its settings and seed, so any moment of it can be drawn alone.
use std::f32::consts::{PI, TAU};

/// Moments in a run. The first picture is step 0.
pub const STEPS: usize = 240;
const SUBSTEPS: usize = 4;
pub const GRID: [usize; 2] = [80, 45];
pub const CELLS: usize = GRID[0] * GRID[1];
pub const HALF_WIDTH: f32 = 8.0 / 9.0;
pub const COILS: usize = 8;
pub const MAX_PLANKTON: usize = 220;
const MAX_WIRES: usize = 1000;
/// Squares the picture is divided into, each knowing what may show in it.
pub const TILES: [usize; 2] = [48, 27];
pub const NEAR_PLANKTON: usize = 8;
pub const NEAR_WIRES: usize = 16;
/// Where each part of a row of numbers starts: plankton, coils, the stir, lists of
/// plankton, then what doesn't change, which runs on over the rows.
pub const COILS_AT: usize = 256;
pub const STIR_AT: usize = COILS_AT + COILS;
pub const LISTS_AT: usize = 512;
pub const STILL_AT: usize = LISTS_AT + TILES[0] * TILES[1] * NEAR_PLANKTON / 4;
pub const STILL_WIDTH: usize = CELLS - STILL_AT;
pub const WIRE_LISTS: usize = MAX_WIRES * 2;

/// Silt around a coil at which it counts as buried, and at which it is clear again.
const BURIED: f32 = 0.50;
const CLEAR: f32 = 0.32;
const STIR_STEPS: usize = 14;
const WIRE_LENGTH: f32 = 0.017;
/// What a coil draws while no note drives it.
const IDLE: f32 = 0.06;

pub fn coil_place(k: usize) -> [f32; 2] {
    let a = TAU * (k as f32 + 0.5) / COILS as f32 - PI / 2.0;
    [0.62 * a.cos(), 0.33 * a.sin()]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Event {
    Buried,
    Linked,
    Stirred,
}

#[derive(Clone, Copy, Debug)]
pub struct Happening {
    pub step: usize,
    pub event: Event,
    /// The coil it happened to. Coil 0 for a stir.
    pub coil: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct Plankter {
    pub at: [f32; 2],
    pub heading: f32,
    iron: f32,
    /// Steps lived and to live.
    age: f32,
    life: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Coil {
    pub current: f32,
    /// Silt around it.
    pub silt: f32,
    pub glow: f32,
    pub on: bool,
}

/// One length of a grown thread. `born` and `gone` are in steps.
#[derive(Clone, Copy, Debug)]
pub struct Wire {
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub born: f32,
    pub gone: f32,
    pub thick: f32,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub silt: Vec<f32>,
    pub bath: Vec<f32>,
    pub plankton: Vec<Plankter>,
    pub coils: [Coil; COILS],
    /// How far the stir has spread, or below zero without one.
    pub stir: f32,
}

impl Step {
    /// Bit `n` is set while coil `n` is on.
    pub fn word(&self) -> u8 {
        self.coils.iter().enumerate().fold(0, |word, (k, coil)| word | u8::from(coil.on) << k)
    }

    #[cfg(test)]
    fn iron(&self) -> f32 {
        self.silt.iter().chain(&self.bath).sum::<f32>() + self.plankton.iter().map(|p| p.iron).sum::<f32>()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Recipe {
    pub seed: u32,
    pub plankton: usize,
    /// Dissolved iron per square at the start.
    pub iron: f32,
    /// Coils on at which the tank is stirred. More than there are never stirs.
    pub stir_at: usize,
    /// How hard the chord of a new byte pushes the coils that play it, 0 to 1.
    pub echo: f32,
}

pub struct Tank {
    pub steps: Vec<Step>,
    pub wires: Vec<Wire>,
    pub events: Vec<Happening>,
}

struct Dice(u32);
impl Dice {
    /// 0 to 1.
    fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9);
        let mut n = self.0;
        n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
        n = (n ^ (n >> 15)).wrapping_mul(0x846c_a68b);
        ((n ^ (n >> 16)) >> 8) as f32 / 16_777_216.0
    }
    fn sway(&mut self) -> f32 { self.roll() + self.roll() - 1.0 }
}

fn square(at: [f32; 2]) -> usize {
    let along = |v: f32, half: f32, n: usize| (((v + half) * GRID[1] as f32) as usize).min(n - 1);
    along(at[0], HALF_WIDTH, GRID[0]) + GRID[0] * along(at[1], 0.5, GRID[1])
}

fn middle(cell: usize) -> [f32; 2] {
    let size = 1.0 / GRID[1] as f32;
    [((cell % GRID[0]) as f32 + 0.5) * size - HALF_WIDTH, ((cell / GRID[0]) as f32 + 0.5) * size - 0.5]
}

fn apart(a: [f32; 2], b: [f32; 2]) -> f32 { (a[0] - b[0]).hypot(a[1] - b[1]) }

/// The field, from coils seen end on as poles. pond.wgsl has the same sum.
pub fn field(currents: &[f32; COILS], at: [f32; 2]) -> [f32; 2] {
    let mut sum = [0.0; 2];
    for (k, current) in currents.iter().enumerate() {
        let c = coil_place(k);
        let d = [at[0] - c[0], at[1] - c[1]];
        let pull = current / (d[0] * d[0] + d[1] * d[1] + 0.002);
        sum[0] += d[0] * pull;
        sum[1] += d[1] * pull;
    }
    sum
}

/// A thread on its way from one coil to another.
struct Growing {
    tip: [f32; 2],
    aim: usize,
    wander: f32,
    wait: usize,
}

/// `heard` is how hard the notes drive each coil on steps 1 onwards, 0 to 1. Without any,
/// the currents swing by themselves.
pub fn run(recipe: Recipe, heard: Option<&[[f32; COILS]]>) -> Tank {
    let mut dice = Dice(recipe.seed.wrapping_mul(0x85eb_ca6b) ^ 0x1962);
    // Each coil's current swings slowly at its own rate, neighbours starting opposed.
    let swings: [[f32; 2]; COILS] = std::array::from_fn(|k| {
        [0.7 + 1.5 * dice.roll(), 0.5 * k as f32 + 0.25 * dice.sway()]
    });
    let currents = |step: f32| -> [f32; COILS] {
        std::array::from_fn(|k| (TAU * (swings[k][0] * step / STEPS as f32 + swings[k][1]) + PI / 3.0).sin())
    };
    let born = |dice: &mut Dice, fresh: bool| {
        let life = 34.0 + 50.0 * dice.roll();
        Plankter {
            at: [1.7 * (dice.roll() - 0.5), 0.94 * (dice.roll() - 0.5)],
            heading: TAU * dice.roll(), iron: 0.0,
            age: if fresh { life * dice.roll() } else { 0.0 }, life,
        }
    };
    let mut now = Step {
        silt: vec![0.0; CELLS],
        bath: (0..CELLS).map(|_| recipe.iron * (0.7 + 0.6 * dice.roll())).collect(),
        plankton: (0..recipe.plankton.min(MAX_PLANKTON)).map(|_| born(&mut dice, true)).collect(),
        coils: std::array::from_fn(|k| Coil { current: currents(0.0)[k], ..Default::default() }),
        stir: -1.0,
    };
    let around: [Vec<usize>; COILS] = std::array::from_fn(|k| {
        (0..CELLS).filter(|&c| apart(middle(c), coil_place(k)) < 0.075).collect()
    });
    let mut tank = Tank { steps: vec![now.clone()], wires: Vec::new(), events: Vec::new() };
    let mut growing: Vec<Growing> = Vec::new();
    let mut buried = [false; COILS];
    let mut linked = [false; COILS];
    let mut full = 0;
    let mut echo = [0.0_f32; COILS];
    let mut word = 0;
    let mut stirring = None;
    let mut moved = vec![0.0; CELLS];
    let dt = 1.0 / SUBSTEPS as f32;

    for step in 1..=STEPS {
        let swing = currents(step as f32);
        let notes: [f32; COILS] = std::array::from_fn(|k| heard.and_then(|h| h.get(step - 1)).map_or(0.0, |h| h[k]));
        // Notes set how strong a coil is. Its slow swing still says which pole faces up.
        let flow: [f32; COILS] = std::array::from_fn(|k| {
            let pole = swing[k] / (swing[k].abs() + 0.15);
            let own = if heard.is_some() { pole * (IDLE + (1.0 - IDLE) * notes[k]) } else { swing[k] };
            (own + pole * echo[k]).clamp(-1.0, 1.0)
        });
        let spread = stirring.map(|since: usize| 1.25 * (step - since) as f32 / STIR_STEPS as f32);
        for _ in 0..SUBSTEPS {
            for i in 0..now.plankton.len() {
                let p = &mut now.plankton[i];
                let b = field(&flow, p.at);
                let strength = b[0].hypot(b[1]);
                let turn = if strength > 0.0 { (b[1] * p.heading.cos() - b[0] * p.heading.sin()) / strength } else { 0.0 };
                p.heading += dt * (0.55 * (strength * 0.4).min(1.0) * turn + 0.9 * dice.sway());
                let speed = 0.0085 * dt * (0.6 + 0.8 * dice.roll());
                let mut go = [p.heading.cos() * speed, p.heading.sin() * speed];
                if let Some(spread) = spread {
                    // The stir carries them round the tank.
                    let push = 0.02 * dt * (1.0 - (apart(p.at, [0.0; 2]) - spread).abs() * 3.0).max(0.0);
                    go[0] += -p.at[1] * push * 4.0;
                    go[1] += p.at[0] * push * 4.0;
                }
                for (axis, half) in [(0, HALF_WIDTH - 0.02), (1, 0.48)] {
                    p.at[axis] += go[axis];
                    if p.at[axis].abs() > half {
                        p.at[axis] = p.at[axis].clamp(-half, half);
                        p.heading = if axis == 0 { PI - p.heading } else { -p.heading };
                    }
                }
                let here = square(p.at);
                let bite = (0.34 * dt * now.bath[here]).min((1.0 - p.iron).max(0.0));
                now.bath[here] -= bite;
                p.iron += bite;
                // They shed a little all the time, more near a strong coil, and the rest at death.
                let shed = p.iron * (dt * 0.05 * (1.0 + strength * 0.25)).min(1.0);
                p.iron -= shed;
                now.silt[here] += shed;
                p.age += dt;
                if p.age >= p.life {
                    now.silt[here] += p.iron;
                    now.plankton[i] = born(&mut dice, false);
                }
            }
            // Silt creeps towards the coils, and heaps slump.
            moved.copy_from_slice(&now.silt);
            for cell in 0..CELLS {
                let s = now.silt[cell];
                if s < 1e-5 { continue; }
                let (x, y) = (cell % GRID[0], cell / GRID[0]);
                let at = middle(cell);
                let mut pull = [0.0_f32; 2];
                for (k, current) in flow.iter().enumerate() {
                    let c = coil_place(k);
                    let d = [c[0] - at[0], c[1] - at[1]];
                    let w = current.abs() / (d[0] * d[0] + d[1] * d[1] + 0.004);
                    pull = [pull[0] + d[0] * w, pull[1] + d[1] * w];
                }
                for axis in 0..2 {
                    let (place, n, stride) = if axis == 0 { (x, GRID[0], 1) } else { (y, GRID[1], GRID[0]) };
                    let next = if pull[axis] > 0.0 { (place + 1 < n).then(|| cell + stride) } else { (place > 0).then(|| cell - stride) };
                    let Some(next) = next else { continue };
                    let creep = s * (pull[axis].abs() * 0.022 * dt).min(0.2);
                    moved[cell] -= creep;
                    moved[next] += creep;
                }
                for next in [(x > 0).then(|| cell.wrapping_sub(1)), (x + 1 < GRID[0]).then(|| cell + 1),
                    (y > 0).then(|| cell.wrapping_sub(GRID[0])), (y + 1 < GRID[1]).then(|| cell + GRID[0])].into_iter().flatten() {
                    let slump = ((s - now.silt[next]).max(0.0) * 0.012 + (s - 1.0).max(0.0) * 0.12) * dt;
                    moved[cell] -= slump;
                    moved[next] += slump;
                }
            }
            std::mem::swap(&mut now.silt, &mut moved);
            if let Some(spread) = spread {
                for cell in 0..CELLS {
                    if apart(middle(cell), [0.0; 2]) < spread {
                        let gone = now.silt[cell] * 0.45 * dt;
                        now.silt[cell] -= gone;
                        now.bath[cell] += gone;
                    }
                }
            }
            // Dissolved iron evens out, faster while stirred.
            let mix = if spread.is_some() { 0.22 } else { 0.05 } * dt;
            moved.copy_from_slice(&now.bath);
            for cell in 0..CELLS {
                for (next, inside) in [(cell + 1, cell % GRID[0] + 1 < GRID[0]), (cell + GRID[0], cell + GRID[0] < CELLS)] {
                    if inside {
                        let flow = (now.bath[cell] - now.bath[next]) * mix;
                        moved[cell] -= flow;
                        moved[next] += flow;
                    }
                }
            }
            std::mem::swap(&mut now.bath, &mut moved);
        }

        let mut tell = |event, coil| tank.events.push(Happening { step, event, coil });
        for k in 0..COILS {
            let coil = &mut now.coils[k];
            coil.current = flow[k];
            coil.glow = (coil.glow * 0.86).max(0.5 * notes[k]).max(0.5 * echo[k]);
            coil.silt = around[k].iter().map(|&c| now.silt[c].min(1.5)).sum::<f32>() / around[k].len() as f32;
            let was = buried[k];
            buried[k] = coil.silt > if was { CLEAR } else { BURIED };
            if buried[k] && !was && stirring.is_none() {
                coil.glow = 1.0;
                tell(Event::Buried, k);
                // Its thread makes for a coil that is still off, a near one with the opposite pole first.
                let aim = (0..COILS)
                    .filter(|&j| j != k && !buried[j] && !linked[j] && growing.iter().all(|g| g.aim != j))
                    .map(|j| (apart(coil_place(j), coil_place(k)) * (0.6 + 0.8 * dice.roll()) * if flow[j] * flow[k] > 0.0 { 1.7 } else { 1.0 }, j))
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((_, aim)) = aim {
                    growing.push(Growing { tip: coil_place(k), aim, wander: 0.0, wait: 3 });
                }
            }
        }
        let mut length = |from: [f32; 2], turn: f32, born: f32, thick: f32, spare: usize| {
            let to = [from[0] + WIRE_LENGTH * turn.cos(), from[1] + WIRE_LENGTH * turn.sin()];
            if tank.wires.len() < spare { tank.wires.push(Wire { from, to, born, gone: f32::INFINITY, thick }); }
            to
        };
        growing.retain_mut(|g| {
            if stirring.is_some() { return false; }
            if g.wait > 0 { g.wait -= 1; return true; }
            for half in 0..2 {
                let when = step as f32 - 0.5 + 0.5 * half as f32;
                let goal = coil_place(g.aim);
                g.wander = 0.8 * g.wander + 0.75 * dice.sway();
                let way = (goal[1] - g.tip[1]).atan2(goal[0] - g.tip[0]) + g.wander;
                if dice.roll() < 0.24 {
                    let mut twig = g.tip;
                    let mut lean = way + if dice.roll() < 0.5 { 0.9 } else { -0.9 };
                    for n in 0..3 + (6.0 * dice.roll()) as usize {
                        lean += 0.5 * dice.sway();
                        twig = length(twig, lean, when + 0.7 * n as f32, 0.5, MAX_WIRES - 300);
                    }
                }
                g.tip = length(g.tip, way, when, 1.0, MAX_WIRES);
                if apart(g.tip, goal) < 0.035 {
                    linked[g.aim] = true;
                    now.coils[g.aim].glow = 1.0;
                    tank.events.push(Happening { step, event: Event::Linked, coil: g.aim });
                    return false;
                }
            }
            true
        });
        for k in 0..COILS { now.coils[k].on = buried[k] || linked[k]; }
        let on = now.coils.iter().filter(|c| c.on).count();
        full = if on >= recipe.stir_at { full + 1 } else { 0 };
        if full > 8 && stirring.is_none() {
            stirring = Some(step);
            linked = [false; COILS];
            growing.clear();
            tank.events.push(Happening { step, event: Event::Stirred, coil: 0 });
            for wire in tank.wires.iter_mut().filter(|w| w.gone.is_infinite()) {
                wire.gone = step as f32 + apart(wire.from, [0.0; 2]) / 1.25 * STIR_STEPS as f32;
            }
            for k in 0..COILS { now.coils[k].on = buried[k]; }
        }
        // On a Parametron Ring two equal bits side by side sound a harmonic, and opposite
        // bits cancel it. The coils of every pair that sounds feel the new chord.
        for e in &mut echo { *e *= 0.8; }
        if now.word() != word {
            word = now.word();
            for pair in 0..COILS / 2 {
                if (word >> (2 * pair)) & 1 == (word >> (2 * pair + 1)) & 1 {
                    echo[2 * pair] = recipe.echo;
                    echo[2 * pair + 1] = recipe.echo;
                }
            }
        }
        now.stir = stirring.map_or(-1.0, |since| (step - since) as f32 / STIR_STEPS as f32);
        // Long enough for the silt to go as well as for the wave to pass.
        if stirring.is_some_and(|since| step >= since + STIR_STEPS + 4) { stirring = None; full = 0; }
        tank.steps.push(now.clone());
    }
    tank
}

impl Tank {
    /// The run as two pictures of numbers, a row for every step.
    pub fn pack(&self) -> [Vec<[f32; 4]>; 2] {
        let mut ground = Vec::with_capacity(CELLS * (STEPS + 1));
        let mut rest = vec![[0.0; 4]; CELLS * (STEPS + 1)];
        for (n, step) in self.steps.iter().enumerate() {
            ground.extend(step.silt.iter().zip(&step.bath).map(|(&s, &b)| [s, b, 0.0, 0.0]));
            let row = &mut rest[n * CELLS..][..CELLS];
            for (out, p) in row.iter_mut().zip(&step.plankton) {
                // Nothing at both ends of a life, so one may start somewhere else.
                let here = (p.age / 4.0).min((p.life - p.age) / 4.0).clamp(0.0, 1.0);
                *out = [p.at[0], p.at[1], p.heading.rem_euclid(TAU), here + 2.0 * (15.0 * p.iron.min(1.0)).round()];
            }
            for (out, c) in row[COILS_AT..].iter_mut().zip(&step.coils) {
                *out = [c.current, c.silt, c.glow, f32::from(c.on)];
            }
            row[STIR_AT] = [step.stir, 0.0, 0.0, 0.0];
            let next = self.steps.get(n + 1).unwrap_or(step);
            let mut used = [0; TILES[0] * TILES[1]];
            for (i, (a, b)) in step.plankton.iter().zip(&next.plankton).enumerate() {
                tiles_near(a.at, if apart(a.at, b.at) < 0.1 { b.at } else { a.at }, 0.030, |tile| {
                    if used[tile] < NEAR_PLANKTON {
                        row[LISTS_AT + tile * NEAR_PLANKTON / 4 + used[tile] / 4][used[tile] % 4] = (i + 1) as f32;
                        used[tile] += 1;
                    }
                });
            }
        }
        let mut still = |n: usize, value: [f32; 4]| rest[(n / STILL_WIDTH) * CELLS + STILL_AT + n % STILL_WIDTH] = value;
        let never = 2.0 * STEPS as f32;
        for (i, w) in self.wires.iter().enumerate() {
            still(2 * i, [w.from[0], w.from[1], w.to[0], w.to[1]]);
            still(2 * i + 1, [w.born, w.gone.min(never), w.thick, 0.0]);
        }
        for (tile, list) in self.wire_lists().iter().enumerate() {
            for (n, four) in list.chunks(4).take(NEAR_WIRES / 4).enumerate() {
                still(WIRE_LISTS + tile * NEAR_WIRES / 4 + n, std::array::from_fn(|k| four.get(k).map_or(0.0, |i| (i + 1) as f32)));
            }
        }
        [ground, rest]
    }

    fn wire_lists(&self) -> Vec<Vec<usize>> {
        let mut lists = vec![Vec::new(); TILES[0] * TILES[1]];
        for (i, w) in self.wires.iter().enumerate() {
            tiles_near(w.from, w.to, 0.010, |tile| lists[tile].push(i));
        }
        // Main threads before twigs, should a square ever overflow.
        for list in &mut lists { list.sort_by(|&a, &b| self.wires[b].thick.total_cmp(&self.wires[a].thick)); }
        lists
    }
}

/// Every square within `margin` of the box around two places.
fn tiles_near(a: [f32; 2], b: [f32; 2], margin: f32, mut each: impl FnMut(usize)) {
    let n = TILES[1] as f32;
    let along = |v: f32, half: f32, most: usize| ((v + half) * n).clamp(0.0, most as f32 - 1.0) as usize;
    let range = |axis: usize, half: f32, most: usize| {
        along(a[axis].min(b[axis]) - margin, half, most)..=along(a[axis].max(b[axis]) + margin, half, most)
    };
    for y in range(1, 0.5, TILES[1]) {
        for x in range(0, HALF_WIDTH, TILES[0]) { each(y * TILES[0] + x); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USUAL: Recipe = Recipe { seed: 1, plankton: 160, iron: 0.2, stir_at: 7, echo: 0.0 };

    #[test]
    fn a_tank_silts_up_wires_itself_and_is_stirred_without_losing_iron() {
        for seed in 1..7 {
            let tank = run(Recipe { seed, ..USUAL }, None);
            assert_eq!(tank.steps.len(), STEPS + 1);
            let start = tank.steps[0].iron();
            for step in &tank.steps {
                assert!((step.iron() - start).abs() < 0.01 * start, "seed {seed}: {} of {start}", step.iron());
                assert!(step.silt.iter().chain(&step.bath).all(|v| v.is_finite() && *v >= -1e-3));
                assert!(step.plankton.iter().all(|p| p.at[0].abs() < HALF_WIDTH && p.at[1].abs() < 0.5));
            }
            let words: std::collections::BTreeSet<_> = tank.steps.iter().map(Step::word).collect();
            let count = |event| tank.events.iter().filter(|h| h.event == event).count();
            println!("seed {seed}: {} words, buried {} linked {} stirred {} wires {} most {}", words.len(), count(Event::Buried), count(Event::Linked), count(Event::Stirred), tank.wires.len(), tank.wire_lists().iter().map(Vec::len).max().unwrap());
            println!("  {}", tank.steps.iter().step_by(6).map(|s| format!("{:02X}", s.word())).collect::<Vec<_>>().join(" "));
            assert_eq!(tank.steps[0].word(), 0);
            assert!(words.len() >= 8, "seed {seed}");
            assert!(count(Event::Buried) > 2 && count(Event::Linked) > 1 && count(Event::Stirred) > 0, "seed {seed}");
        }
    }

    #[test]
    fn runs_repeat_and_everything_that_shows_is_listed() {
        let tank = run(USUAL, None);
        let packed = tank.pack();
        assert_eq!(packed, run(USUAL, None).pack());
        assert_ne!(packed, run(Recipe { seed: 2, ..USUAL }, None).pack());
        assert!(packed.iter().all(|layer| layer.len() == CELLS * (STEPS + 1)));
        assert!(WIRE_LISTS + TILES[0] * TILES[1] * NEAR_WIRES / 4 <= STILL_WIDTH * (STEPS + 1));
        let over = tank.wire_lists().iter().filter(|l| l.len() > NEAR_WIRES).count();
        assert!(over <= 12, "{over} squares have more wires than they can list");
        // Never stirring leaves every thread in place.
        let quiet = run(Recipe { stir_at: COILS + 1, ..USUAL }, None);
        assert!(quiet.wires.iter().all(|w| w.gone.is_infinite()) && quiet.steps.iter().all(|s| s.stir < 0.0));
    }

    #[test]
    fn silt_gathers_where_the_notes_are_and_the_chord_feeds_back() {
        let still = Recipe { stir_at: COILS + 1, ..USUAL };
        for seed in 1..3 {
            for played in [[0, 3], [5, 6]] {
                let mut level = [0.0; COILS];
                for k in played { level[k] = 1.0; }
                let tank = run(Recipe { seed, ..still }, Some(&[level; STEPS]));
                let silt = tank.steps[STEPS / 2].coils.map(|c| c.silt);
                let there = played.iter().map(|&k| silt[k]).sum::<f32>() / 2.0;
                let elsewhere = (silt.iter().sum::<f32>() - 2.0 * there) / 6.0;
                println!("seed {seed} {played:?}: {silt:.2?} {}", tank.steps.iter().step_by(8).map(|s| format!("{:02X}", s.word())).collect::<Vec<_>>().join(" "));
                assert!(there > 2.0 * elsewhere, "seed {seed}: {silt:?}");
                let first = tank.events.iter().find(|h| h.event == Event::Buried).unwrap();
                assert!(played.contains(&first.coil), "seed {seed}");
            }
            let (deaf, hears) = (run(Recipe { seed, ..USUAL }, None), run(Recipe { seed, echo: 0.8, ..USUAL }, None));
            let words = |t: &Tank| t.steps.iter().map(Step::word).collect::<Vec<_>>();
            // Nothing is played before the first byte, so nothing comes back before it.
            let first = deaf.events[0].step;
            assert_eq!(words(&deaf)[..=first], words(&hears)[..=first]);
            assert_ne!(words(&deaf), words(&hears), "seed {seed}");
        }
    }
}
