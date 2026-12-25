//! Iron pond: plankton, iron silt and eight coils whose state is a byte. `tank` has the
//! method. A run is worked out once, on Apply; each frame only draws a moment of it.
//! Project files store enum names and bounded integers, never shader text.
use super::*;
use super::colony::Living;
use crate::tracker_edit::EditHistory;
use leviathan_core::{NoteCell, Pattern, NUM_LANES};
use leviathan_gpu::sources::{COMMON, POND};
use tank::{Event, Recipe, Tank, STEPS};

mod tank;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum View {
    #[default]
    Picture,
    /// Coils, iron in the plankton and growing threads on black: lamps for a Light bus.
    Glow,
    /// How deep the silt lies, white deepest.
    Silt,
    /// Which way the field runs, as red right and green up around mid grey.
    Field,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Params {
    view: View,
    living: Living,
    seed: u16,
    moment_pct: u8,
    /// How long a run takes.
    beats: u16,
    plankton: u8,
    iron_pct: u8,
    /// Coils on at which the tank is stirred. 9 never stirs.
    stir_at: u8,
    light_pct: u16,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            view: View::Picture, living: Living::Cycle, seed: 1, moment_pct: 40, beats: 128,
            plankton: 160, iron_pct: 20, stir_at: 7, light_pct: 100,
        }
    }
}

/// Where the byte goes. Kept while the app is open.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Bytes {
    /// Also a note in this lane whenever the byte changes, to quench a Parametron Ring.
    strike: Option<usize>,
}

pub(crate) type Request = Option<(Params, Bytes)>;

impl Params {
    pub(super) fn validate(&self) -> Result<(), String> {
        if !(1..=4096).contains(&self.beats)
            || self.moment_pct > 100
            || !(1..=tank::MAX_PLANKTON as u8).contains(&self.plankton)
            || !(1..=100).contains(&self.iron_pct)
            || !(1..=9).contains(&self.stir_at)
            || self.light_pct > 400
        {
            return Err("Iron pond settings out of range".into());
        }
        Ok(())
    }

    pub(super) fn storage(&self) -> u64 { (tank::CELLS * (STEPS + 1) * 2 * 8) as u64 }

    fn tank(&self) -> Tank {
        tank::run(Recipe {
            seed: self.seed.into(), plankton: self.plankton.into(),
            iron: f32::from(self.iron_pct) / 100.0, stir_at: self.stir_at.into(),
        })
    }

    // Only closed enum choices and bounded integers enter shader source.
    pub(super) fn shader(&self) -> String {
        let coils: Vec<_> = (0..tank::COILS).map(tank::coil_place).map(|[x, y]| format!("vec2f({x:?},{y:?})")).collect();
        let choose = coils.iter().enumerate().map(|(k, at)| format!("if k == {k} {{ return {at}; }}\n")).collect::<String>();
        format!(
            "const scale = 1.0;
const rate = 1.0;
const offset = 0.0;
const PI = 3.14159265359;
const STEPS = {STEPS};
const GRID = vec2i({}, {});
const TILES = vec2i({}, {});
const COILS = {};
const COILS_AT = {};
const STIR_AT = {};
const LISTS_AT = {};
const STILL_AT = {};
const STILL_WIDTH = {};
const WIRE_LISTS = {};
const NEAR_PLANKTON = {};
const NEAR_WIRES = {};
const HALF_WIDTH = {:?};
const show = {}u;
const growing = {}u;
const held = {:?};
const beats = {}.0;
const light = {:?};
fn coil_place(k: i32) -> vec2f {{
{choose}return vec2f(0.0);
}}
{COMMON}{POND}",
            tank::GRID[0], tank::GRID[1], tank::TILES[0], tank::TILES[1], tank::COILS, tank::COILS_AT, tank::STIR_AT,
            tank::LISTS_AT, tank::STILL_AT, tank::STILL_WIDTH, tank::WIRE_LISTS, tank::NEAR_PLANKTON, tank::NEAR_WIRES,
            tank::HALF_WIDTH, self.view as u8, self.living as u8, f32::from(self.moment_pct) / 100.0, self.beats,
            f32::from(self.light_pct) / 100.0,
        )
    }

    /// The step shown on this beat of the song. pond.wgsl has the same clock.
    fn step_at(&self, beat: f64) -> usize {
        let t = beat.max(0.0) / f64::from(self.beats);
        let part = match self.living {
            Living::Held => f64::from(self.moment_pct) / 100.0,
            Living::Once => t.min(1.0),
            Living::Cycle => (t.fract() / 0.94).min(1.0),
            Living::BackAndForth => 1.0 - (1.0 - 2.0 * (0.5 * t).fract()).abs(),
        };
        // Rows fall between beats, so forgive a rounding error at the step's edge.
        ((part * STEPS as f64 + 1e-6) as usize).min(STEPS)
    }

    /// Set every row's byte to the coils' as this pattern plays from this beat of the
    /// song. Gives how many times the byte changes.
    fn write(&self, bytes: Bytes, pattern: &mut Pattern, from: f64) -> usize {
        let tank = self.tank();
        let rate = pattern.rate.rows_per_beat();
        let rows = pattern.length;
        if let Some(lane) = bytes.strike { pattern.lanes[lane][..rows].fill(NoteCell::default()); }
        let mut last = None;
        let mut changes = 0;
        for row in 0..rows {
            let word = tank.steps[self.step_at(from + row as f64 / rate)].word();
            pattern.automation[row].byte_word = word;
            pattern.automation[row].byte_override = true;
            if last != Some(word) {
                changes += usize::from(last.is_some());
                if let Some(lane) = bytes.strike {
                    pattern.lanes[lane][row] = NoteCell { active: true, midi: 60, velocity: 100, ..Default::default() };
                }
            }
            last = Some(word);
        }
        changes
    }

    fn story(&self) -> String {
        let tank = self.tank();
        let scale = f64::from(self.beats) / STEPS as f64 * if self.living == Living::Cycle { 0.94 } else { 1.0 };
        let mut text = String::new();
        for h in &tank.events {
            let what = match h.event {
                Event::Buried => format!("silt buries coil {}", h.coil + 1),
                Event::Linked => format!("a thread reaches coil {}", h.coil + 1),
                Event::Stirred => "the tank is stirred".to_owned(),
            };
            text += &format!("Beat {:.1}: {what} · {:02X}\n", h.step as f64 * scale, tank.steps[h.step].word());
        }
        if text.is_empty() { "Nothing reaches a coil. Try more iron or plankton.".into() } else { text }
    }

    /// Gives what to write when the user asks for it.
    pub(super) fn edit(&mut self, ui: &mut egui::Ui) -> Option<Bytes> {
        ui.horizontal_wrapped(|ui| {
            ui.label("Run");
            ui.selectable_value(&mut self.living, Living::Once, "Once").on_hover_text("From the start of the song.");
            ui.selectable_value(&mut self.living, Living::Cycle, "Cycle");
            ui.selectable_value(&mut self.living, Living::BackAndForth, "Back and forth");
            ui.selectable_value(&mut self.living, Living::Held, "Held");
            if self.living == Living::Held {
                ui.add(egui::DragValue::new(&mut self.moment_pct).range(0..=100).prefix("Moment ").suffix("%"));
            } else {
                ui.add(egui::DragValue::new(&mut self.beats).range(1..=4096).prefix("Over ").suffix(" beats"));
            }
            ui.add(egui::DragValue::new(&mut self.seed).prefix("Seed "));
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.plankton).range(1..=tank::MAX_PLANKTON as u8).prefix("Plankton "));
            ui.add(egui::DragValue::new(&mut self.iron_pct).range(1..=100).prefix("Iron ").suffix("%"))
                .on_hover_text("Iron dissolved in the water at the start. More buries the coils sooner.");
            ui.add(egui::DragValue::new(&mut self.stir_at).range(1..=9).prefix("Stir at ").custom_formatter(|v, _| {
                if v > 8.0 { "never".into() } else { format!("{v} coils") }
            })).on_hover_text("How many coils may be on before the tank is stirred and starts again.");
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Show");
            ui.selectable_value(&mut self.view, View::Picture, "Picture");
            ui.selectable_value(&mut self.view, View::Glow, "Glow").on_hover_text("Only what shines, as lamps for a Light bus.");
            ui.selectable_value(&mut self.view, View::Silt, "Silt").on_hover_text("White where the iron lies deepest. A matte or height.");
            ui.selectable_value(&mut self.view, View::Field, "Field").on_hover_text("Which way the field runs: red right, green up. For Displace.");
            ui.add(egui::DragValue::new(&mut self.light_pct).range(0..=400).prefix("Light ").suffix("%"));
        });
        ui.collapsing("Story", |ui| {
            // Worked out again only when a setting changes.
            let id = ui.id().with("story");
            let known: Option<(Params, String)> = ui.data(|data| data.get_temp(id));
            let text = match known {
                Some((params, text)) if params == *self => text,
                _ => {
                    let text = match self.validate() { Ok(()) => self.story(), Err(error) => error };
                    ui.data_mut(|data| data.insert_temp(id, (*self, text.clone())));
                    text
                }
            };
            ui.label(text);
        });
        ui.collapsing("Byte", |ui| {
            let id = egui::Id::new("pond bytes");
            let mut bytes: Bytes = ui.data(|data| data.get_temp(id)).unwrap_or_default();
            ui.small("Each coil is a bit, on while silt buries it or a thread has reached it. Coil 1 is just right of the top; the rest follow clockwise.");
            ui.horizontal_wrapped(|ui| {
                let mut strike = bytes.strike.is_some();
                ui.checkbox(&mut strike, "Note on each change")
                    .on_hover_text("Replaces a lane's notes with one wherever the byte changes. Patch its gate to a Parametron Ring's Quench.");
                let mut lane = bytes.strike.unwrap_or(NUM_LANES - 1) + 1;
                if strike { ui.add(egui::DragValue::new(&mut lane).range(1..=NUM_LANES).prefix("Lane ")); }
                bytes.strike = strike.then_some(lane - 1);
            });
            let write = ui.button("Write into this pattern").on_hover_text(
                "Sets the ByteBus of every row in the pattern you are editing to the coils' byte while it plays. Undo works.").clicked();
            ui.data_mut(|data| data.insert_temp(id, bytes));
            write.then_some(bytes)
        }).body_returned.flatten()
    }
}

impl FeedbackViewport {
    /// Do what the Byte button asked for, if it was pressed. `from` is the beat of the
    /// song this pattern starts on.
    pub(crate) fn write_pond_bytes(&mut self, pattern: &mut Pattern, history: &mut EditHistory, from: f64) -> Option<String> {
        let (params, bytes) = self.pond_bytes.take()?;
        if let Err(error) = params.validate() { return Some(error); }
        let mut changes = 0;
        history.edit(pattern, |pattern| { changes = params.write(bytes, pattern, from); true });
        Some(format!("Wrote the pond's byte into this pattern. It changes {changes} times."))
    }
}

/// Work out the run and hand it to the GPU.
pub(super) fn fill(rs: &egui_wgpu::RenderState, params: &Params) -> Result<wgpu::TextureView, String> {
    let (width, height) = (tank::CELLS as u32, STEPS as u32 + 1);
    if rs.device.limits().max_texture_dimension_2d < width { return Err("The iron pond needs larger textures than this GPU has".into()); }
    let bytes: Vec<u8> = params.tank().pack().iter().flat_map(|layer| leviathan_gpu::half_floats(layer)).collect();
    Ok(numbers(rs, "iron pond", width, height, &bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pond_settings_validate_and_round_trip() {
        let mut cfg = Settings::default();
        assert!(!serde_json::to_string(&cfg).unwrap().contains("pond"));
        cfg.passes[1] = Pass { effect: Effect::Pond, source: 0, delay: 1 };
        for view in [View::Picture, View::Glow, View::Silt, View::Field] {
            cfg.ponds[1] = Params { view, seed: 9, ..Default::default() };
            assert!(cfg.plan().is_ok());
            let saved = serde_json::to_string(&cfg).unwrap();
            assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
            validate_wgsl_contract(&cfg.ponds[1].shader()).unwrap();
        }
        for bad in [Params { stir_at: 10, ..Default::default() }, Params { plankton: 0, ..Default::default() }, Params { beats: 0, ..Default::default() }] {
            assert!(bad.validate().is_err());
        }
        assert!(serde_json::from_str::<Params>(r#"{"shader":"x"}"#).is_err());
        assert!(Params::default().story().contains("the tank is stirred"));
    }

    #[test]
    fn the_byte_lands_on_the_rows_that_show_it() {
        let params = Params { beats: 32, living: Living::Once, ..Default::default() };
        let tank = params.tank();
        let mut pattern = Pattern::default();
        let before = pattern.clone();
        let mut history = EditHistory::default();
        let mut changes = 0;
        // The second half of the run goes into a pattern that starts on beat 16.
        assert!(history.edit(&mut pattern, |p| { changes = params.write(Bytes { strike: Some(6) }, p, 16.0); true }));
        assert!(changes > 5);
        let mut struck = 0;
        for row in 0..64 {
            let word = tank.steps[((16.0 + row as f64 / 4.0) / 32.0 * STEPS as f64 + 1e-6) as usize].word();
            assert_eq!(pattern.automation[row].fixed_byte(), Some(word), "row {row}");
            let changed = row == 0 || pattern.automation[row - 1].byte_word != word;
            assert_eq!(pattern.lanes[6][row].active, changed);
            struck += usize::from(changed);
        }
        assert_eq!(struck, changes + 1);
        assert_eq!(pattern.lanes[5], before.lanes[5]);
        assert!(history.undo(&mut pattern, &mut 120.0));
        assert!(pattern.lanes == before.lanes && pattern.automation == before.automation);
        // The clock turns round and repeats as the shader's does.
        let at = |living, beat| Params { living, beats: 10, ..params }.step_at(beat);
        assert_eq!((at(Living::BackAndForth, 5.0), at(Living::BackAndForth, 15.0), at(Living::BackAndForth, 20.0)), (120, 120, 0));
        assert_eq!((at(Living::Cycle, 4.7), at(Living::Cycle, 14.7), at(Living::Cycle, 9.9)), (120, 120, STEPS));
        assert_eq!((at(Living::Once, 99.0), at(Living::Held, 3.0)), (STEPS, 96));
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn a_run_plays_with_the_song_and_backwards() {
        for view in [View::Picture, View::Glow, View::Silt, View::Field] {
            let rs = crate::gpu_view::tests::headless_render_state();
            let (width, height) = (320, 180);
            let mut gpu = GpuPingPong::new(&rs, width, height);
            let mut cfg = Settings { width, height, output: 0, ..Default::default() };
            cfg.passes[0] = Pass { effect: Effect::Pond, source: 0, delay: 1 };
            cfg.ponds[0] = Params { view, beats: 16, living: Living::BackAndForth, ..Default::default() };
            gpu.graph = Some(Graph::new(&gpu, cfg, FEEDBACK_SHADER_WGSL).unwrap());
            let seen: Vec<Vec<u8>> = [0.0, 6.0, 16.0, 26.0].iter().map(|&beat| {
                let u = VisualUniforms { width: width as f32, height: height as f32, beat, ..Default::default() };
                gpu.step(&u, &AudioUniforms::default(), &Default::default(), None, Some(Default::default()));
                let _ = rs.device.poll(wgpu::Maintain::Wait);
                let read = gpu.optical_readback.as_mut().unwrap();
                let (_, rx) = read.pending.take().unwrap();
                rx.recv().unwrap().unwrap();
                let image = read.buffer.slice(..).get_mapped_range().to_vec();
                read.buffer.unmap();
                image
            }).collect();
            assert!(seen[1] == seen[3], "{view:?} is not the same on the way back");
            assert!(seen[0] != seen[1] && seen[1] != seen[2], "{view:?} stands still");
            if view == View::Silt { assert!(seen[0].chunks_exact(4).all(|p| p[..3] == [0; 3]), "the tank starts clear"); }
        }
    }
}
