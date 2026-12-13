//! Edited Ion programs per lane, their project form, and the Ion panel window.

use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::ion::{IonPartState, IonProgram};
use leviathan_dsp::ion_lane::{self, IonPrograms};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// One edited program per lane (lanes without one play the init program),
/// and each lane's wheel positions.
#[derive(Clone, Default)]
pub struct IonSettings {
    programs: Option<Arc<IonPrograms>>,
    wheels: [[f32; 3]; NUM_LANES],
}

impl IonSettings {
    pub fn program(&self, lane: usize) -> IonProgram {
        self.programs.as_deref().and_then(|programs| programs[lane]).unwrap_or_else(ion_lane::init_program)
    }

    pub fn set(&mut self, lane: usize, program: IonProgram) {
        let programs = self.programs.get_or_insert_with(|| Arc::new([None; NUM_LANES]));
        Arc::make_mut(programs)[lane] = Some(program);
    }

    pub fn wheels(&self, lane: usize) -> [f32; 3] {
        self.wheels[lane]
    }

    pub fn set_wheels(&mut self, lane: usize, wheels: [f32; 3]) {
        self.wheels[lane] = ion_lane::clamp_wheels(wheels);
    }

    pub fn apply(&self, host: &crate::ion_host::IonLaneHost) {
        host.set_programs(self.programs.as_deref());
        for (lane, wheels) in self.wheels.iter().enumerate() {
            host.set_wheels(lane, *wheels);
        }
    }

    pub fn to_file(&self) -> IonFile {
        IonFile {
            programs: std::array::from_fn(|lane| {
                self.programs.as_deref().and_then(|programs| programs[lane].as_ref())
                    .map(|program| ion_lane::program_words(program).to_vec())
            }),
            wheels: self.wheels,
        }
    }

    /// `None` if a saved program or wheel has a number out of range.
    pub fn from_file(file: &IonFile) -> Option<Self> {
        let mut settings = Self::default();
        for (lane, wheels) in file.wheels.iter().enumerate() {
            if ion_lane::clamp_wheels(*wheels) != *wheels {
                return None;
            }
            settings.wheels[lane] = *wheels;
        }
        for (lane, words) in file.programs.iter().enumerate() {
            if let Some(words) = words {
                settings.set(lane, ion_lane::program_from_words(words)?);
            }
        }
        Some(settings)
    }
}

/// Saved programs as plain numbers, field by field (`ion_lane::program_words`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IonFile {
    #[serde(default)]
    programs: [Option<Vec<f32>>; NUM_LANES],
    /// Pitch, M1 and M2 wheel per lane.
    #[serde(default, skip_serializing_if = "wheels_at_rest")]
    wheels: [[f32; 3]; NUM_LANES],
}

fn wheels_at_rest(wheels: &[[f32; 3]; NUM_LANES]) -> bool {
    wheels.iter().flatten().all(|v| *v == 0.0)
}

impl IonFile {
    pub fn is_default(&self) -> bool {
        self.programs.iter().all(Option::is_none) && wheels_at_rest(&self.wheels)
    }
}

/// What the Ion window changed this frame.
#[derive(Default)]
pub struct IonEdits {
    pub program: Option<usize>,
    pub wheels: Option<usize>,
}

pub struct IonUi {
    open: bool,
    syx_path: Option<String>,
    status: String,
    state: crate::ion_panel::IonPanelState,
    parts: Box<[IonPartState; NUM_LANES]>,
}

impl Default for IonUi {
    fn default() -> Self {
        Self {
            open: false,
            syx_path: None,
            status: String::new(),
            state: Default::default(),
            parts: Box::new(std::array::from_fn(|_| ion_lane::panel_part(ion_lane::init_program()))),
        }
    }
}

impl IonUi {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn button(&mut self, ui: &mut egui::Ui, lane: usize) {
        if ui.button("Ion panel…").clicked() {
            self.open = true;
            self.state.active_part = lane;
        }
    }

    /// Draws the panel window; says which lane's program or wheels it changed.
    pub fn draw(&mut self, ctx: &egui::Context, settings: &mut IonSettings) -> IonEdits {
        let mut edits = IonEdits::default();
        if !self.open {
            return edits;
        }
        for (lane, part) in self.parts.iter_mut().enumerate() {
            part.program = settings.program(lane);
            part.wheels = settings.wheels(lane);
        }
        let mut open = true;
        egui::Window::new("Ion").open(&mut open).resizable(true).default_width(760.0).show(ctx, |ui| {
            ui.small("Parts A–H are lanes 1–8. Programs are saved with the project; each lane's knobs bend its program.");
            let actions = crate::ion_panel::show_ion_right_pane(ui, &mut self.state, &mut self.parts, None);
            let lane = self.state.active_part.min(NUM_LANES - 1);
            if actions.reset_init_patch {
                self.parts[lane].program = ion_lane::init_program();
            }
            if actions.request_import_syx {
                self.syx_path.get_or_insert_with(String::new);
            }
            if actions.request_midi_pull_edit {
                self.status = "Pulling an edit buffer from a hardware Micron is not wired up yet.".into();
            }
            let mut loaded = false;
            let mut imported = false;
            if let Some(path) = &mut self.syx_path {
                ui.horizontal(|ui| {
                    ui.label("Program .syx:");
                    ui.text_edit_singleline(path);
                    if ui.button("Load into this part").clicked() {
                        match load_syx(path.trim()) {
                            Ok((program, name)) => {
                                self.parts[lane].program = program;
                                self.status = format!("Loaded \"{name}\" into lane {}.", lane + 1);
                                loaded = true;
                                imported = true;
                            }
                            Err(error) => self.status = error,
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        loaded = true;
                    }
                });
            }
            if loaded {
                self.syx_path = None;
            }
            if !self.status.is_empty() {
                ui.small(&self.status);
            }
            if actions.program_changed || actions.reset_init_patch || imported {
                settings.set(lane, self.parts[lane].program);
                edits.program = Some(lane);
            }
            if self.parts[lane].wheels != settings.wheels(lane) {
                settings.set_wheels(lane, self.parts[lane].wheels);
                edits.wheels = Some(lane);
            }
        });
        self.open = open;
        edits
    }
}

/// A single-program Ion/Micron SysEx file and its program name.
fn load_syx(path: &str) -> Result<(IonProgram, String), String> {
    let bytes = std::fs::read(path).map_err(|error| format!("Could not read {path}: {error}"))?;
    let mut name = [0u8; 15];
    let mut program = ion_lane::init_program();
    leviathan_dsp::ion::parse_ion_program_sysex(&bytes, &mut name, &mut program)
        .map_err(|error| format!("Not an Ion single-program dump ({error:?})."))?;
    Ok((program, String::from_utf8_lossy(&name).trim_end_matches(['\0', ' ']).to_string()))
}
