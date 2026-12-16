//! The primary input is a graph edge. The second image is always the
//! previous completed frame of this mesh bus, already retained by the graph.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Mode {
    Off,
    Paint,
    Glow,
    Unlit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Projection {
    Object,
    Screen,
    Reflection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Material {
    mode: Mode,
    projection: Projection,
    mix_pct: u16,
    tiles_pct: u16,
    turn_deg: i16,
    history_pct: u16,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            mode: Mode::Off,
            projection: Projection::Object,
            mix_pct: 80,
            tiles_pct: 100,
            turn_deg: 0,
            history_pct: 0,
        }
    }
}

impl Material {
    pub(super) fn uses_history(&self) -> bool {
        self.history_pct != 0 && self.mix_pct != 0
    }

    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub(super) fn active(self) -> bool {
        self.mode != Mode::Off
    }

    pub(super) fn validate(self) -> Result<(), String> {
        if self.mix_pct > 100
            || !(10..=800).contains(&self.tiles_pct)
            || !(-180..=180).contains(&self.turn_deg)
            || self.history_pct > 98
        {
            return Err("Mesh material mix, tiling, rotation or history out of range".into());
        }
        Ok(())
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Bus texture");
            for mode in [Mode::Off, Mode::Paint, Mode::Glow, Mode::Unlit] {
                ui.selectable_value(&mut self.mode, mode, format!("{mode:?}"));
            }
        });
        if !self.active() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Mapping");
            for projection in [
                Projection::Object,
                Projection::Screen,
                Projection::Reflection,
            ] {
                ui.selectable_value(&mut self.projection, projection, format!("{projection:?}"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.mix_pct)
                    .range(0..=100)
                    .prefix("Mix ")
                    .suffix("%"),
            );
            ui.add(
                egui::DragValue::new(&mut self.tiles_pct)
                    .range(10..=800)
                    .prefix("Tiles ")
                    .suffix("%"),
            );
            ui.add(
                egui::DragValue::new(&mut self.turn_deg)
                    .range(-180..=180)
                    .prefix("Spin ")
                    .suffix("°"),
            );
            ui.add(
                egui::DragValue::new(&mut self.history_pct)
                    .range(0..=98)
                    .prefix("History ")
                    .suffix("%"),
            );
        });
        ui.small(
            "Choose the texture source above. History blends in this mesh bus’s previous frame.",
        );
    }

    pub(super) fn shader(self) -> String {
        let mode = match self.mode {
            Mode::Off => 0,
            Mode::Paint => 1,
            Mode::Glow => 2,
            Mode::Unlit => 3,
        };
        let projection = match self.projection {
            Projection::Object => 0,
            Projection::Screen => 1,
            Projection::Reflection => 2,
        };
        format!(
            "const texture_mode = {mode}u; const mapping = {projection}u;
            const texture_mix = {}.0 / 100.0; const tiles = {}.0 / 100.0;
            const spin = {}.0; const memory_mix = {}.0 / 100.0;",
            self.mix_pct, self.tiles_pct, self.turn_deg, self.history_pct
        )
    }
}
