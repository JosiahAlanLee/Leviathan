//! Colonies: leaf skin, frogspawn or a reef whose cells decide for themselves.
//! `life` has the method. A life is worked out once, on Apply; each
//! frame only draws a moment of it, so any frame can be drawn alone.
//! Project files store enum names, a small tree of them and bounded integers, never
//! shader text.
use super::*;
use leviathan_gpu::sources::{COLONY, COLONY_FLAT, COLONY_SOLID, COMMON};
use life::{Action, Event, Life, Rule, Sense, Spell, World, STEPS};
use crate::tracker_edit::{EditHistory, Scale, ScaleLock};
use leviathan_core::{NoteCell, Pattern, NUM_LANES};

mod life;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum View {
    #[default]
    Picture,
    /// Births, deaths and changes on black: lamps for a Light bus.
    Glow,
    /// The cells alone, clear around them (black when flat): bodies for a Light bus, or a
    /// layer to blend.
    Body,
    /// How near everything is, white nearest.
    Depth,
    /// Which way every surface faces, as red right, green up and blue towards the viewer.
    Normals,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Living {
    /// Stays at the moment the Moment setting says.
    Held,
    /// Lives once from the start of the song.
    #[default]
    Once,
    /// Lives, then starts again.
    Cycle,
    /// Lives, then runs backwards to the first cell.
    BackAndForth,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Params {
    world: World,
    view: View,
    living: Living,
    seed: u16,
    moment_pct: u8,
    /// How long a life takes.
    beats: u16,
    weather_pct: u8,
    weather_from_pct: u8,
    weather_until_pct: u8,
    flash_pct: u16,
    hue_deg: u16,
    /// How round and deep it looks. 0 draws it flat, as colonies saved without this are.
    #[serde(default)]
    depth_pct: u8,
    /// The world's own rules unless some are given.
    #[serde(skip_serializing_if = "Option::is_none")]
    rules: Option<Rule>,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            world: World::Skin,
            view: View::Picture,
            living: Living::Once,
            seed: 2,
            moment_pct: 100,
            beats: 64,
            weather_pct: 0,
            weather_from_pct: 60,
            weather_until_pct: 80,
            flash_pct: 100,
            hue_deg: 0,
            depth_pct: 100,
            rules: None,
        }
    }
}

/// How to turn what happens in a life into notes. Kept while the app is open.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Notes {
    lane: usize,
    /// Every kind of event, or one.
    only: Option<Event>,
    root: u8,
    scale: Scale,
    lowest: u8,
    octaves: u8,
    /// Rows a note has at least to itself.
    space: usize,
}

impl Default for Notes {
    fn default() -> Self {
        Self { lane: 0, only: None, root: 0, scale: Scale::MinorPentatonic, lowest: 48, octaves: 2, space: 1 }
    }
}

const MAX_RULES: usize = 63;
const MAX_DEPTH: usize = 12;
const MAX_VALUE: u32 = 20_000;

fn in_range(rule: &Rule) -> bool {
    match rule {
        Rule::Do(_) => true,
        Rule::Ask(_, over, yes, no) => *over <= MAX_VALUE && in_range(yes) && in_range(no),
    }
}

impl Params {
    pub(super) fn validate(&self) -> Result<(), String> {
        if !(1..=4096).contains(&self.beats)
            || self.moment_pct > 100
            || self.weather_pct > 100
            || self.weather_from_pct > 100
            || self.weather_until_pct > 100
            || self.flash_pct > 400
            || self.hue_deg > 360
            || self.depth_pct > 200
        {
            return Err("Colony settings out of range".into());
        }
        if let Some(rules) = &self.rules {
            if rules.depth() > MAX_DEPTH || rules.len() > MAX_RULES || !in_range(rules) {
                return Err(format!("A colony's rules have at most {MAX_RULES} questions and actions, {MAX_DEPTH} deep"));
            }
            if !rules.fits(self.world) {
                return Err(format!("These colony rules don't belong to {:?}", self.world));
            }
        }
        Ok(())
    }

    pub(super) fn storage(&self) -> u64 { (life::WIDTH * (STEPS + 1) * 2 * 8) as u64 }

    fn spell(&self) -> Spell {
        Spell {
            strength: f32::from(self.weather_pct) / 100.0,
            from: f32::from(self.weather_from_pct) / 100.0,
            until: f32::from(self.weather_until_pct) / 100.0,
        }
    }

    pub(super) fn life(&self) -> Life {
        let own;
        let rules = match &self.rules { Some(rules) => rules, None => { own = self.world.rules(); &own } };
        life::live(self.world, rules, self.spell(), self.seed.into())
    }

    // Only closed enum choices and bounded integers enter shader source.
    pub(super) fn shader(&self) -> String {
        let spell = self.spell();
        // A flat picture has no depth to show, so those views always draw the solid one.
        let solid = self.depth_pct > 0 || matches!(self.view, View::Depth | View::Normals);
        let drawn = if solid { COLONY_SOLID } else { COLONY_FLAT };
        format!(
            "const scale = 1.0;
const rate = 1.0;
const offset = 0.0;
const PI = 3.14159265359;
const STEPS = {STEPS};
const TILES = vec2i({}, {});
const HALF_WIDTH = {:?};
const world = {}u;
const show = {}u;
const growing = {}u;
const held = {:?};
const beats = {}.0;
const storm = {:?};
const storm_from = {:?};
const storm_until = {:?};
const flash = {:?};
const hue = {:?};
const solid = {:?};
{COMMON}{COLONY}{drawn}",
            life::TILES[0], life::TILES[1], life::HALF_WIDTH, self.world as u8, self.view as u8,
            self.living as u8, f32::from(self.moment_pct) / 100.0, self.beats, spell.strength, spell.from, spell.until,
            f32::from(self.flash_pct) / 100.0, f32::from(self.hue_deg).to_radians(), f32::from(if self.depth_pct > 0 { self.depth_pct } else { 100 }) / 100.0,
        )
    }

    // Cycle reserves its last 6% for the transition in colony.wgsl.
    fn first_beat(&self, step: usize) -> f64 {
        let part = step as f64 / STEPS as f64;
        let scale = if self.living == Living::Cycle { 0.94 } else { 1.0 };
        scale * part * f64::from(self.beats)
    }

    /// The beats within a stretch of the song on which this step of the life is shown.
    /// They match the shader's clock.
    fn beats_of(&self, step: usize, from: f64, until: f64) -> Vec<f64> {
        let part = step as f64 / STEPS as f64;
        let life = f64::from(self.beats);
        let again = |first: f64, every: f64| {
            let mut round = ((from - first) / every).ceil().max(0.0);
            let mut beats = Vec::new();
            while first + round * every < until {
                beats.push(first + round * every);
                round += 1.0;
            }
            beats
        };
        let mut beats = match self.living {
            // A still picture has no time of its own, so its life fills the stretch.
            Living::Held => vec![from + part * (until - from)],
            Living::Once => vec![self.first_beat(step)],
            Living::Cycle => again(self.first_beat(step), life),
            Living::BackAndForth => [again(part * life, 2.0 * life), again((2.0 - part) * life, 2.0 * life)].concat(),
        };
        beats.retain(|beat| (from..until).contains(beat));
        beats
    }

    /// Write this life's events over one lane, from this beat of the song. Higher cells
    /// play higher notes, and several at once play louder. Gives the notes written.
    fn write(&self, notes: Notes, pattern: &mut Pattern, from: f64) -> usize {
        let rows = pattern.length;
        let rate = pattern.rate.rows_per_beat();
        let mut found: Vec<(usize, f32, u32)> = Vec::new();
        for happening in self.life().events.iter().filter(|h| notes.only.is_none_or(|only| only == h.event)) {
            for beat in self.beats_of(happening.step, from, from + rows as f64 / rate) {
                found.push((((beat - from) * rate + 1e-6) as usize, 0.5 - happening.at[1], 1));
            }
        }
        found.retain(|&(row, ..)| row < rows);
        if found.is_empty() { return 0; }
        found.sort_by_key(|(row, ..)| *row);
        let mut spaced: Vec<(usize, f32, u32)> = Vec::new();
        for next in found {
            match spaced.last_mut() {
                Some(last) if next.0 < last.0 + notes.space => last.2 += 1,
                _ => spaced.push(next),
            }
        }
        let lane = &mut pattern.lanes[notes.lane];
        lane[..rows].fill(NoteCell::default());
        let tuned = ScaleLock { root: notes.root, scale: notes.scale };
        for &(row, height, times) in &spaced {
            let midi = f32::from(notes.lowest) + height.clamp(0.0, 1.0) * 12.0 * f32::from(notes.octaves);
            lane[row] = NoteCell {
                active: true,
                midi: tuned.quantize(midi.round() as u8),
                velocity: (64 + 12 * times.min(5)) as u8,
                ..Default::default()
            };
        }
        spaced.len()
    }

    /// Settings for writing notes, and whether to do it now.
    fn edit_notes(&self, ui: &mut egui::Ui) -> Option<Notes> {
        let id = egui::Id::new("colony notes");
        let mut notes: Notes = ui.data(|data| data.get_temp(id)).unwrap_or_default();
        let kinds = self.world.kinds();
        if matches!(notes.only, Some(Event::Became(kind)) if usize::from(kind) >= kinds.len()) { notes.only = None; }
        let name = |only: Option<Event>| match only {
            None => "Everything".to_owned(),
            Some(Event::Became(kind)) => format!("Became {}", kinds[usize::from(kind)]),
            Some(event) => format!("{event:?}"),
        };
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("which").selected_text(name(notes.only)).show_ui(ui, |ui| {
                let own = match self.world { World::Skin => vec![Event::Born], World::Spawn => vec![Event::Hatched], World::Reef => vec![Event::Born, Event::Forked] };
                let changes = (0..kinds.len() as u8).map(Event::Became);
                for only in std::iter::once(None).chain(own.into_iter().chain(changes).map(Some)) {
                    ui.selectable_value(&mut notes.only, only, name(only));
                }
            });
            let mut lane = notes.lane + 1;
            ui.add(egui::DragValue::new(&mut lane).range(1..=NUM_LANES).prefix("Lane "));
            notes.lane = lane - 1;
            ui.add(egui::DragValue::new(&mut notes.space).range(1..=16).prefix("Space ").suffix(" rows"))
                .on_hover_text("At most one note in this many rows. The rest make it louder.");
        });
        ui.horizontal_wrapped(|ui| {
            const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
            egui::ComboBox::from_id_salt("root").width(44.0).selected_text(NAMES[usize::from(notes.root)]).show_ui(ui, |ui| {
                for (i, name) in NAMES.iter().enumerate() { ui.selectable_value(&mut notes.root, i as u8, *name); }
            });
            egui::ComboBox::from_id_salt("scale").selected_text(notes.scale.label()).show_ui(ui, |ui| {
                for scale in Scale::ALL { ui.selectable_value(&mut notes.scale, scale, scale.label()); }
            });
            ui.add(egui::DragValue::new(&mut notes.lowest).range(12..=96).prefix("From note "));
            ui.add(egui::DragValue::new(&mut notes.octaves).range(1..=5).prefix("Octaves "))
                .on_hover_text("Cells higher in the picture play higher notes.");
        });
        let write = ui.button("Write into this pattern").on_hover_text(
            "Replaces the lane's notes in the pattern you are editing with what happens in the picture while it plays. If no events match, the lane stays unchanged. Undo works.").clicked();
        ui.data_mut(|data| data.insert_temp(id, notes));
        write.then_some(notes)
    }

    /// What happens in this life, and on which beat it first does.
    fn story(&self) -> String {
        let life = self.life();
        let kinds = self.world.kinds();
        let mut told: std::collections::BTreeMap<Event, (usize, usize)> = Default::default();
        for happening in &life.events {
            told.entry(happening.event).or_insert((happening.step, 0)).1 += 1;
        }
        let mut lines: Vec<_> = told.into_iter().collect();
        lines.sort_by_key(|(_, (step, _))| *step);
        let mut text = String::new();
        for (event, (step, times)) in lines {
            let name = match event {
                Event::Born => "born".to_owned(),
                Event::Forked => "forked".to_owned(),
                Event::Hatched => "hatched".to_owned(),
                Event::Became(kind) => format!("became {}", kinds[usize::from(kind)]),
            };
            let beat = self.first_beat(step);
            text += &format!("Beat {beat:.1}: first {name}, {times} in all\n");
        }
        let left: Vec<_> = kinds.iter().zip(life.counts[STEPS]).filter(|(_, n)| *n > 0).map(|(kind, n)| format!("{n} {kind}")).collect();
        text + "The end: " + &left.join(", ")
    }

    /// Gives notes to write when the user asks for them.
    pub(super) fn edit(&mut self, ui: &mut egui::Ui) -> Option<Notes> {
        ui.horizontal_wrapped(|ui| {
            for (world, hint) in [(World::Skin, "Leaf skin: cells divide and some become pores."),
                (World::Spawn, "Frogspawn: eggs develop and hatch."), (World::Reef, "Coral that reaches for the light and forks.")] {
                if ui.selectable_value(&mut self.world, world, format!("{world:?}")).on_hover_text(hint).changed() { self.rules = None; }
            }
            ui.add(egui::DragValue::new(&mut self.seed).prefix("Seed "));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Life");
            ui.selectable_value(&mut self.living, Living::Once, "Once").on_hover_text("From the start of the song.");
            ui.selectable_value(&mut self.living, Living::Cycle, "Cycle");
            ui.selectable_value(&mut self.living, Living::BackAndForth, "Back and forth").on_hover_text("Lives, then runs backwards to the start.");
            ui.selectable_value(&mut self.living, Living::Held, "Held");
            if self.living == Living::Held {
                ui.add(egui::DragValue::new(&mut self.moment_pct).range(0..=100).prefix("Moment ").suffix("%"));
            } else {
                ui.add(egui::DragValue::new(&mut self.beats).range(1..=4096).prefix("Over ").suffix(" beats"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            let mut name = self.world.weather().to_owned();
            name[..1].make_ascii_uppercase();
            ui.add(egui::DragValue::new(&mut self.weather_pct).range(0..=100).prefix(format!("{name} ")).suffix("%"))
                .on_hover_text("How bad it gets. The usual rules react at about half.");
            if self.weather_pct > 0 {
                ui.add(egui::DragValue::new(&mut self.weather_from_pct).range(0..=100).prefix("From ").suffix("%"));
                ui.add(egui::DragValue::new(&mut self.weather_until_pct).range(0..=100).prefix("Until ").suffix("%"))
                    .on_hover_text("Shares of the whole life.");
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Show");
            ui.selectable_value(&mut self.view, View::Picture, "Picture");
            ui.selectable_value(&mut self.view, View::Glow, "Glow").on_hover_text("Only what is happening, as lamps for a Light bus.");
            ui.selectable_value(&mut self.view, View::Body, "Body").on_hover_text("The cells alone: bodies for a Light bus, or a layer to blend. Clear around them unless Depth is 0%.");
            ui.selectable_value(&mut self.view, View::Depth, "Depth").on_hover_text("How near everything is, white nearest. For compositing.");
            ui.selectable_value(&mut self.view, View::Normals, "Normals").on_hover_text("Which way surfaces face: red right, green up, blue towards you. For relighting.");
            ui.add(egui::DragValue::new(&mut self.depth_pct).range(0..=200).prefix("Depth ").suffix("%"))
                .on_hover_text("How round and deep the cells look. 0% is flat.");
            ui.add(egui::DragValue::new(&mut self.flash_pct).range(0..=400).prefix("Events ").suffix("%"))
                .on_hover_text("How brightly a cell lights up when something happens to it.");
            ui.add(egui::DragValue::new(&mut self.hue_deg).range(0..=360).prefix("Hue ").suffix("°"));
        });
        ui.collapsing("Rules", |ui| {
            ui.small("Every cell answers these questions about 160 times in its life, and does what it finds at the end.");
            let own = self.rules.is_some();
            let mut rules = self.rules.clone().unwrap_or_else(|| self.world.rules());
            let before = rules.clone();
            let spare = rules.len() + 2 <= MAX_RULES;
            edit_rule(ui, self.world, &mut rules, "", 1, spare, &mut 0);
            if rules != before { self.rules = Some(rules); }
            if own && ui.button("Usual rules").clicked() { self.rules = None; }
        });
        ui.collapsing("Story", |ui| {
            // Worked out again only when a setting changes.
            let id = ui.id().with("story");
            let known: Option<(Params, String)> = ui.data(|data| data.get_temp(id));
            let text = match known {
                Some((params, text)) if params == *self => text,
                _ => {
                    let text = match self.validate() { Ok(()) => self.story(), Err(error) => error };
                    ui.data_mut(|data| data.insert_temp(id, (self.clone(), text.clone())));
                    text
                }
            };
            ui.label(text);
        });
        ui.collapsing("Notes", |ui| self.edit_notes(ui)).body_returned.flatten()
    }
}

fn sense_name(world: World, sense: Sense) -> String {
    match sense {
        Sense::Near(kind) => format!("{} touching", world.kinds()[usize::from(kind)]),
        Sense::Is(kind) => format!("is {}", world.kinds()[usize::from(kind)]),
        Sense::Weather => world.weather().to_owned(),
        Sense::Crowd => "cells touching".to_owned(),
        other => format!("{other:?}").to_lowercase(),
    }
}

fn action_name(world: World, action: Action) -> String {
    match action {
        Action::Become(kind) => format!("become {}", world.kinds()[usize::from(kind)]),
        other => format!("{other:?}").to_lowercase(),
    }
}

fn edit_rule(ui: &mut egui::Ui, world: World, rule: &mut Rule, lead: &str, depth: usize, spare: bool, count: &mut usize) {
    *count += 1;
    let id = *count;
    let kinds = 0..world.kinds().len() as u8;
    let mut instead = None;
    ui.horizontal(|ui| {
        ui.add_space(14.0 * (depth - 1) as f32);
        if !lead.is_empty() { ui.weak(lead); }
        match rule {
            Rule::Do(action) => {
                egui::ComboBox::from_id_salt(("action", id)).selected_text(action_name(world, *action)).show_ui(ui, |ui| {
                    for choice in world.actions().iter().copied().chain(kinds.clone().map(Action::Become)) {
                        ui.selectable_value(action, choice, action_name(world, choice));
                    }
                });
                if spare && depth < MAX_DEPTH && ui.small_button("Ask first").on_hover_text("Put a question here.").clicked() {
                    instead = Some(Rule::Ask(Sense::Chance, 500, Box::new(rule.clone()), Box::new(Rule::Do(Action::Rest))));
                }
            }
            Rule::Ask(sense, over, yes, no) => {
                egui::ComboBox::from_id_salt(("sense", id)).selected_text(sense_name(world, *sense)).show_ui(ui, |ui| {
                    use Sense::*;
                    for choice in [Chance, Age, Size, Stage, Crowd, Height, Light, Room, Weather].into_iter()
                        .chain(kinds.clone().map(Is)).chain(kinds.clone().map(Near)) {
                        if ui.selectable_value(sense, choice, sense_name(world, choice)).changed() {
                            *over = if matches!(choice, Near(_) | Crowd) { 0 } else { 500 };
                        }
                    }
                });
                if !matches!(sense, Sense::Is(_)) {
                    let mut value = f64::from(*over) / 1000.0;
                    if ui.add(egui::DragValue::new(&mut value).range(0.0..=f64::from(MAX_VALUE) / 1000.0).speed(0.005).max_decimals(3).prefix("over ")).changed() {
                        *over = (value * 1000.0).round() as u32;
                    }
                }
                ui.menu_button("Remove", |ui| {
                    if ui.button("Keep the yes branch").clicked() { instead = Some((**yes).clone()); ui.close_menu(); }
                    if ui.button("Keep the no branch").clicked() { instead = Some((**no).clone()); ui.close_menu(); }
                });
            }
        }
    });
    if let Some(new) = instead {
        *rule = new;
    } else if let Rule::Ask(_, _, yes, no) = rule {
        edit_rule(ui, world, yes, "yes", depth + 1, spare, count);
        edit_rule(ui, world, no, "no", depth + 1, spare, count);
    }
}

impl FeedbackViewport {
    /// Do what the Notes button asked for, if it was pressed. `from` is the beat of the
    /// song this pattern starts on.
    pub(crate) fn write_colony_notes(&mut self, pattern: &mut Pattern, history: &mut EditHistory, from: f64) -> Option<String> {
        let (params, notes) = *self.colony_notes.take()?;
        if let Err(error) = params.validate() { return Some(error); }
        let mut written = 0;
        history.edit(pattern, |pattern| {
            let before = pattern.lanes[notes.lane];
            written = params.write(notes, pattern, from);
            pattern.lanes[notes.lane] != before
        });
        Some(match written {
            0 => format!("No matching events in this pattern. Lane {} unchanged.", notes.lane + 1),
            1 => format!("Wrote 1 note into lane {}.", notes.lane + 1),
            n => format!("Wrote {n} notes into lane {}.", notes.lane + 1),
        })
    }
}

pub(crate) type Request = Option<Box<(Params, Notes)>>;

/// Work out the life and hand it to the GPU.
pub(super) fn live(rs: &egui_wgpu::RenderState, params: &Params) -> Result<wgpu::TextureView, String> {
    let (width, height) = (life::WIDTH as u32, STEPS as u32 + 1);
    if rs.device.limits().max_texture_dimension_2d < width { return Err("Colony needs larger textures than this GPU has".into()); }
    let bytes: Vec<u8> = params.life().pack().iter().flat_map(|layer| leviathan_gpu::half_floats(layer)).collect();
    Ok(numbers(rs, "colony", width, height, &bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colony_settings_validate_and_round_trip() {
        let mut cfg = Settings::default();
        assert!(!serde_json::to_string(&cfg).unwrap().contains("colon"));
        cfg.passes[1] = Pass { effect: Effect::Colony, source: 0, delay: 1 };
        for world in [World::Skin, World::Spawn, World::Reef] {
            cfg.colonies[1] = Params { world, weather_pct: 100, rules: Some(world.rules()), ..Default::default() };
            assert!(cfg.plan().is_ok());
            let saved = serde_json::to_string(&cfg).unwrap();
            assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
            validate_wgsl_contract(&cfg.colonies[1].shader()).unwrap();
            assert!(cfg.colonies[1].story().contains("The end: "));
        }
        // Rules from another world, too deep or out of range are refused before they run.
        let with = |rules| Params { rules: Some(rules), ..Default::default() }.validate();
        assert!(with(World::Reef.rules()).is_err());
        let ask = |over, inner| Rule::Ask(Sense::Chance, over, Box::new(inner), Box::new(Rule::Do(Action::Rest)));
        assert!(with(ask(500, Rule::Do(Action::Divide))).is_ok());
        assert!(with(ask(MAX_VALUE + 1, Rule::Do(Action::Divide))).is_err());
        assert!(with((0..MAX_DEPTH).fold(Rule::Do(Action::Rest), |inner, _| ask(1, inner))).is_err());
        assert!(serde_json::from_str::<Params>(r#"{"shader":"x"}"#).is_err());
        // Colonies saved before there was depth stay flat; new ones have it.
        assert_eq!(serde_json::from_str::<Params>(r#"{"world":"Reef"}"#).unwrap().depth_pct, 0);
        assert_eq!(Params::default().depth_pct, 100);
        assert!(Params { depth_pct: 201, ..Default::default() }.validate().is_err());
    }

    #[test]
    fn cycle_story_uses_the_same_clock_as_notes() {
        let params = Params { world: World::Reef, living: Living::Cycle, beats: 100, ..Default::default() };
        let first = params.life().events[0].step;
        let beat = params.beats_of(first, 0., 100.)[0];
        assert!(params.story().starts_with(&format!("Beat {beat:.1}:")));
        assert_eq!(params.first_beat(STEPS), 94.);
    }

    #[test]
    fn events_become_notes_where_the_picture_shows_them() {
        let params = Params { world: World::Reef, beats: 32, ..Default::default() };
        let life = params.life();
        let mut pattern = Pattern::default();
        let beats = pattern.duration_beats();
        assert_eq!(beats, 16.0);
        let notes = Notes { lane: 2, only: Some(Event::Forked), root: 9, ..Default::default() };
        pattern.lanes[2][1] = NoteCell { active: true, midi: 1, ..Default::default() };
        pattern.lanes[3][1] = pattern.lanes[2][1];
        // The second half of the life goes into a pattern that starts on beat 16.
        let mut history = EditHistory::default();
        let before = pattern.clone();
        let mut rows = std::collections::BTreeSet::new();
        for h in life.events.iter().filter(|h| h.event == Event::Forked) {
            let beat = h.step as f64 / STEPS as f64 * 32.0 - beats;
            if (0.0..beats).contains(&beat) { rows.insert((beat * 4.0 + 1e-6) as usize); }
        }
        assert!(rows.len() > 3);
        let mut written = 0;
        assert!(history.edit(&mut pattern, |p| { written = params.write(notes, p, beats); true }));
        assert_eq!(written, rows.len());
        for (row, cell) in pattern.lanes[2].iter().enumerate() {
            assert_eq!(cell.active, rows.contains(&row), "row {row}");
            // A minor pentatonic.
            if cell.active { assert!([9, 0, 2, 4, 7].contains(&(cell.midi % 12)) && (46..=74).contains(&cell.midi)); }
        }
        assert_eq!(pattern.lanes[3], before.lanes[3]);
        assert!(history.undo(&mut pattern, &mut 120.0));
        assert_eq!(pattern.lanes, before.lanes);
        assert_eq!(params.write(notes, &mut pattern, 32.5), 0, "life is over");
        assert_eq!(pattern.lanes, before.lanes);
        let absent = Notes { only: Some(Event::Hatched), ..notes };
        assert_eq!(params.write(absent, &mut pattern, 0.), 0);
        assert_eq!(pattern.lanes, before.lanes);
        // Repeats and reversals fall where the shader shows them.
        let at = |living, step, from, until| Params { living, beats: 10, ..params.clone() }.beats_of(step, from, until);
        assert_eq!(at(Living::BackAndForth, STEPS / 2, 0.0, 40.0), [5.0, 25.0, 15.0, 35.0]);
        assert_eq!(at(Living::Cycle, STEPS / 2, 10.0, 30.0), [14.7, 24.7]);
        assert_eq!(at(Living::Held, STEPS / 2, 16.0, 32.0), [24.0]);
        let sparse = params.write(Notes { only: None, space: 8, ..notes }, &mut pattern, 0.0);
        let filled: Vec<_> = (0..64).filter(|&row| pattern.lanes[2][row].active).collect();
        assert!(filled.len() == sparse && filled.windows(2).all(|w| w[1] - w[0] >= 8));
    }

    fn picture(params: &Params, beats: &[f32]) -> Vec<Vec<u8>> {
        let rs = crate::gpu_view::tests::headless_render_state();
        let (width, height) = (320, 180);
        let mut gpu = GpuPingPong::new(&rs, width, height);
        let mut cfg = Settings { width, height, output: 0, ..Default::default() };
        cfg.passes[0] = Pass { effect: Effect::Colony, source: 0, delay: 1 };
        cfg.colonies[0] = params.clone();
        gpu.graph = Some(Graph::new(&gpu, cfg, FEEDBACK_SHADER_WGSL).unwrap());
        beats.iter().map(|&beat| {
            let u = VisualUniforms { width: width as f32, height: height as f32, beat, ..Default::default() };
            gpu.step(&u, &AudioUniforms::default(), &Default::default(), None, Some(Default::default()));
            let _ = rs.device.poll(wgpu::Maintain::Wait);
            let read = gpu.optical_readback.as_mut().unwrap();
            let (_, rx) = read.pending.take().unwrap();
            rx.recv().unwrap().unwrap();
            let image = read.buffer.slice(..).get_mapped_range().to_vec();
            read.buffer.unmap();
            image
        }).collect()
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn a_life_plays_with_the_song_and_backwards() {
        let covered = |image: &[u8]| image.chunks_exact(4).filter(|p| p[0].max(p[1]).max(p[2]) > 12).count();
        for world in [World::Skin, World::Spawn, World::Reef] {
            let body = Params { world, view: View::Body, beats: 16, living: Living::BackAndForth, ..Default::default() };
            let seen = picture(&body, &[0.0, 8.0, 16.0, 24.0, 32.0]);
            assert!(covered(&seen[0]) > 50, "{world:?}");
            if world != World::Spawn { assert!(covered(&seen[2]) > 4 * covered(&seen[0]), "{world:?}"); }
            assert!(seen[1] != seen[2]);
            // The solid look and its plates follow the same clock.
            for view in [View::Depth, View::Normals] {
                let plate = picture(&Params { view, ..body.clone() }, &[0.0, 8.0, 16.0, 24.0]);
                assert!(plate[1] != plate[2], "{world:?} {view:?}");
                if world != World::Spawn { assert!(plate[1] == plate[3], "{world:?} {view:?}"); }
                let levels: std::collections::BTreeSet<_> = plate[2].chunks_exact(4).map(|p| (p[0], p[1], p[2])).collect();
                assert!(levels.len() > 24, "{world:?} {view:?} is flat");
                if view == View::Depth { assert!(levels.iter().all(|p| p.0 == p.1 && p.1 == p.2)); }
            }
            let flat = picture(&Params { depth_pct: 0, ..body.clone() }, &[0.0, 8.0, 16.0, 24.0, 32.0]);
            assert!(flat[2] != seen[2] && covered(&flat[2]) > 50, "{world:?}");
            // Tadpoles lash with the beat; everything else is the same on the way back.
            if world != World::Spawn { assert!(flat[1] == flat[3] && flat[0] == flat[4], "{world:?}"); }
            let glow = Params { view: View::Glow, ..body };
            assert!(picture(&glow, &[0.0])[0].chunks_exact(4).all(|p| p[..3] == [0; 3]), "nothing has happened yet");
        }
    }
}
