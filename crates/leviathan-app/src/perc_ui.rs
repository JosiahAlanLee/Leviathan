// SPDX-License-Identifier: BSD-3-Clause
//! Persistent PERC backends and shared lane/modular percussion editors.

use core::f32::consts::TAU;

use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::beater_impulse::{BeaterAlgebra, BeaterParams, BeaterPreset};
use leviathan_dsp::bessel_membrane::{MembraneParams, MembranePreset};
use leviathan_dsp::{fof, scanned, fpga};
use leviathan_dsp::{MachineKind, MachineSpec, PercLaneMode, SynthRack};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    #[default]
    Classic,
    BesselMembrane,
    BeaterImpulse,
    Fof,
    Scanned,
    Fpga,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredAlgebra {
    #[default]
    SplitWindowWarp,
    PureChowning,
    FoldedImpulse,
    XorPhaseByte,
    CrossRingSync,
    DualSpikeFracture,
}

impl From<BeaterAlgebra> for StoredAlgebra {
    fn from(a: BeaterAlgebra) -> Self {
        match a {
            BeaterAlgebra::SplitWindowWarp => Self::SplitWindowWarp,
            BeaterAlgebra::PureChowning => Self::PureChowning,
            BeaterAlgebra::FoldedImpulse => Self::FoldedImpulse,
            BeaterAlgebra::XorPhaseByte => Self::XorPhaseByte,
            BeaterAlgebra::CrossRingSync => Self::CrossRingSync,
            BeaterAlgebra::DualSpikeFracture => Self::DualSpikeFracture,
        }
    }
}

impl From<StoredAlgebra> for BeaterAlgebra {
    fn from(s: StoredAlgebra) -> Self {
        match s {
            StoredAlgebra::SplitWindowWarp => Self::SplitWindowWarp,
            StoredAlgebra::PureChowning => Self::PureChowning,
            StoredAlgebra::FoldedImpulse => Self::FoldedImpulse,
            StoredAlgebra::XorPhaseByte => Self::XorPhaseByte,
            StoredAlgebra::CrossRingSync => Self::CrossRingSync,
            StoredAlgebra::DualSpikeFracture => Self::DualSpikeFracture,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredMembrane {
    pub decay: f32,
    pub strike_radius: f32,
    pub strike_azimuth: f32,
    pub tension_glide: f32,
    pub snare_wire: f32,
    pub shell_mix: f32,
    pub shell_depth: f32,
    pub shell_reflect: f32,
    pub air_cavity: f32,
    pub beater_hardness: f32,
    pub rim_asymmetry: f32,
    pub sympathetic_gain: f32,
}

impl Default for StoredMembrane {
    fn default() -> Self {
        Self::from(MembraneParams::default())
    }
}

impl From<MembraneParams> for StoredMembrane {
    fn from(p: MembraneParams) -> Self {
        Self {
            decay: p.decay,
            strike_radius: p.strike_radius,
            strike_azimuth: p.strike_azimuth,
            tension_glide: p.tension_glide,
            snare_wire: p.snare_wire,
            shell_mix: p.shell_mix,
            shell_depth: p.shell_depth,
            shell_reflect: p.shell_reflect,
            air_cavity: p.air_cavity,
            beater_hardness: p.beater_hardness,
            rim_asymmetry: p.rim_asymmetry,
            sympathetic_gain: p.sympathetic_gain,
        }
    }
}

impl From<StoredMembrane> for MembraneParams {
    fn from(s: StoredMembrane) -> Self {
        Self {
            decay: s.decay,
            strike_radius: s.strike_radius,
            strike_azimuth: s.strike_azimuth,
            tension_glide: s.tension_glide,
            snare_wire: s.snare_wire,
            shell_mix: s.shell_mix,
            shell_depth: s.shell_depth,
            shell_reflect: s.shell_reflect,
            air_cavity: s.air_cavity,
            beater_hardness: s.beater_hardness,
            rim_asymmetry: s.rim_asymmetry,
            sympathetic_gain: s.sympathetic_gain,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredBeater {
    pub algebra: StoredAlgebra,
    pub body_decay: f32,
    pub click_window: f32,
    pub alg_index: f32,
    pub mod_ratio: f32,
    pub pitch_sweep: f32,
    pub click_mix: f32,
    pub body_character: f32,
    pub feedback: f32,
    pub byte_mask: u8,
}

impl Default for StoredBeater {
    fn default() -> Self {
        Self::from(BeaterParams::default())
    }
}

impl From<BeaterParams> for StoredBeater {
    fn from(p: BeaterParams) -> Self {
        Self {
            algebra: p.algebra.into(),
            body_decay: p.body_decay,
            click_window: p.click_window,
            alg_index: p.alg_index,
            mod_ratio: p.mod_ratio,
            pitch_sweep: p.pitch_sweep,
            click_mix: p.click_mix,
            body_character: p.body_character,
            feedback: p.feedback,
            byte_mask: p.byte_mask,
        }
    }
}

impl From<StoredBeater> for BeaterParams {
    fn from(s: StoredBeater) -> Self {
        Self {
            algebra: s.algebra.into(),
            body_decay: s.body_decay,
            click_window: s.click_window,
            alg_index: s.alg_index,
            mod_ratio: s.mod_ratio,
            pitch_sweep: s.pitch_sweep,
            click_mix: s.click_mix,
            body_character: s.body_character,
            feedback: s.feedback,
            byte_mask: s.byte_mask,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LanePercSettings {
    pub engine: Engine,
    pub macro_depth: f32,
    pub membrane: StoredMembrane,
    pub beater: StoredBeater,
    pub scan_values: [f32;8],
    pub fpga_values:[f32;8],
    pub fpga_program:u8,
    pub fpga_sync:u8,
    pub fpga_rewrite:bool,
    pub fpga_bank:u8,
    pub scan_mesh: u8,
    pub scan_path: u8,
    pub fof_values: [f32; 8],
    pub fof_radius: f32,
    pub fof_long: bool,
    pub fof_morph: bool,
    pub fof_source: u8,
    pub fof_gain: f32,
    #[serde(default)]
    pub fof_match_input: bool,
    pub fof_blend: f32,
}

impl Default for LanePercSettings {
    fn default() -> Self {
        Self {
            engine: Engine::Classic,
            macro_depth: 0.75,
            membrane: StoredMembrane::default(),
            beater: StoredBeater::default(),
            fpga_values:fpga::BASE, fpga_program:2, fpga_sync:0, fpga_rewrite:false, fpga_bank:0,
            scan_values: scanned::BASE, scan_mesh: 2, scan_path: 2,
            fof_values: fof::BASE,
            fof_radius: fof::Params::default().radius,
            fof_long: false, fof_morph: false, fof_source: 0,
            fof_match_input: true, fof_gain: 1., fof_blend: 1.,
        }
    }
}

impl LanePercSettings {
    fn formants(self) -> fof::Params {
        fof::Params {
            values: self.fof_values, radius: self.fof_radius,
            source: self.fof_source, blend: self.fof_blend, gain: self.fof_gain, match_input: self.fof_match_input,
            long: self.fof_long, morph: self.fof_morph,
        }
    }

    pub fn spec(self, machine: MachineKind) -> MachineSpec {
        let mut spec = macro_spec(machine, self.engine);
        if machine == MachineKind::ElectroPerc && self.engine == Engine::Fof && self.fof_morph {
            spec.params[6].name = "Vowel";
        }
        spec
    }

    pub fn runtime(self) -> PercLaneMode {
        match self.engine {
            Engine::Classic => PercLaneMode::Classic,
            Engine::Fpga => PercLaneMode::Fpga {
                patch: fpga::Patch { values:self.fpga_values, program:self.fpga_program, sync:self.fpga_sync, rewrite:self.fpga_rewrite, bank:self.fpga_bank },
                macro_depth:self.macro_depth,
            },
            Engine::Scanned => PercLaneMode::Scanned {
                patch: scanned::Patch { values:self.scan_values, mesh:self.scan_mesh, path:self.scan_path },
                macro_depth:self.macro_depth,
            },
            Engine::Fof => PercLaneMode::Fof {
                params: self.formants(),
                macro_depth: self.macro_depth,
            },
            Engine::BesselMembrane => PercLaneMode::BesselMembrane {
                params: self.membrane.into(),
                macro_depth: self.macro_depth,
            },
            Engine::BeaterImpulse => PercLaneMode::BeaterImpulse {
                params: self.beater.into(),
                macro_depth: self.macro_depth,
            },
        }
    }

    pub fn is_valid(self) -> bool {
        self.macro_depth.is_finite()
            && (0.0..=1.0).contains(&self.macro_depth)
            && self.fpga_bank<=5 && self.fpga_program<5 && self.fpga_sync<2 && self.fpga_values.iter().all(|v|(0.0..=1.0).contains(v))
            && self.scan_mesh < 5 && self.scan_path < 4
            && self.scan_values.iter().all(|v| (0.0..=1.0).contains(v))
            && self.formants() == self.formants().sanitized()
            && MembraneParams::from(self.membrane).is_valid()
            && BeaterParams::from(self.beater).is_valid()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PercSettings {
    pub muse: crate::muse_ui::Settings,
    pub version: u8,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    pub lanes: [LanePercSettings; NUM_LANES],
}

impl Default for PercSettings {
    fn default() -> Self {
        Self {
            version: 1,
            muse: Default::default(),
            lanes: [LanePercSettings::default(); NUM_LANES],
        }
    }
}

impl PercSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_valid(&self) -> bool {
        self.version == 1 && self.muse.config().valid() && self.lanes.iter().enumerate().all(|(i, l)| l.is_valid() && l.fof_source as usize != i + 1)
    }

    pub fn active_summary(&self, lane: usize) -> Option<&'static str> {
        match self.lanes.get(lane)?.engine {
            Engine::Classic => None,
            Engine::Fpga => Some("FPGA · 8× logic clock · P0 die stress"),
            Engine::Scanned => Some("Scanned · strike the mesh and scan its shape at note pitch."),
            Engine::Fof => Some("Membrane FOF · pitch strikes the membrane. Lock F1–F3 and their levels independently."),
            Engine::BesselMembrane => Some(
                "Bessel membrane · macro knobs and step locks offset the stored model. Compact mono lane voice; separate center/rim pickups are available in Modular Studio.",
            ),
            Engine::BeaterImpulse => Some(
                "Beater impulse · macro knobs and step locks offset the stored model. Feedback is inactive in Hard Sync.",
            ),
        }
    }

    pub fn apply(self, rack: &mut SynthRack) {
        rack.set_muse(self.muse.config());
        for (lane, cfg) in self.lanes.into_iter().enumerate() {
            rack.set_perc_lane_mode(lane, cfg.runtime());
        }
    }

    #[cfg(test)]
    pub fn test_bessel(&mut self, lane: usize, preset: MembranePreset) {
        self.lanes[lane] = LanePercSettings {
            engine: Engine::BesselMembrane,
            macro_depth: 0.80,
            membrane: preset.params().into(),
            ..LanePercSettings::default()
        };
    }

    #[cfg(test)]
    pub fn test_beater(&mut self, lane: usize, preset: BeaterPreset) {
        self.lanes[lane] = LanePercSettings {
            engine: Engine::BeaterImpulse,
            macro_depth: 0.80,
            beater: preset.params().into(),
            ..LanePercSettings::default()
        };
    }
}

/// Keep machine IDs/default macro values stable while naming the selected PERC backend.
pub fn macro_spec(machine: MachineKind, engine: Engine) -> MachineSpec {
    let mut spec = *machine.spec();
    if machine == MachineKind::ElectroPerc {
        let names = match engine {
            Engine::Classic => return spec,
            Engine::Fpga => fpga::LABELS,
            Engine::Scanned => scanned::LABELS,
            Engine::Fof => ["F1 Hz", "F2 Hz", "F3 Hz", "F1 level", "F2 level", "F3 level", "Bandwidth", "Skin decay"],
            Engine::BesselMembrane => [
                "Decay", "Strike radius", "Air cavity", "Snare", "Rim asymmetry",
                "Hardness", "Shell mix", "Tension glide",
            ],
            Engine::BeaterImpulse => [
                "Body decay", "Algebra", "C:M ratio", "Click mix", "Body character",
                "Algebra index", "Feedback", "Pitch sweep",
            ],
        };
        for (param, name) in spec.params.iter_mut().zip(names) {
            param.name = name;
        }
    }
    spec
}

#[derive(Default)]
pub struct PercUi {
    open: bool,
    lane: usize,
    draft: LanePercSettings,
}

impl PercUi {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn button(&mut self, ui: &mut egui::Ui, lane: usize, settings: &PercSettings) {
        let Some(stored) = settings.lanes.get(lane) else { return; };
        let label = match stored.engine {
            Engine::Classic => "Percussion model…",
            Engine::Fpga => "Percussion: FPGA…",
            Engine::Scanned => "Percussion: Scanned…",
            Engine::Fof => "Percussion: Membrane FOF…",
            Engine::BesselMembrane => "Percussion: Bessel membrane…",
            Engine::BeaterImpulse => "Percussion: Beater impulse…",
        };
        if ui.button(label).clicked() {
            if !self.open || self.lane != lane {
                self.lane = lane;
                self.draft = *stored;
            }
            self.open = true;
        }
    }

    pub fn draw(&mut self, ctx: &egui::Context, settings: &mut PercSettings) -> bool {
        if !self.open { return false; }
        let lane = self.lane.min(NUM_LANES - 1);
        let mut open = self.open;
        let mut committed = false;
        egui::Window::new(format!("Percussion · Lane {}", lane + 1))
            .open(&mut open)
            .resizable(true)
            .default_width(520.0)
            .default_height(580.0)
            .min_width(240.0)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (engine, label) in [
                        (Engine::Classic, "Classic"),
                        (Engine::Scanned, "Scanned"),
                        (Engine::Fpga, "FPGA"),
                        (Engine::Fof, "Membrane FOF"),
                        (Engine::BesselMembrane, "Bessel membrane"),
                        (Engine::BeaterImpulse, "Beater impulse"),
                    ] {
                        let active = self.draft.engine == engine;
                        if crate::audio_widgets::accent_button(
                            ui,
                            label,
                            active,
                            crate::ui_style::ACCENT_AMBER_BG,
                            crate::ui_style::ACCENT_AMBER,
                            crate::ui_style::ACCENT_AMBER,
                        )
                        .clicked()
                        {
                            self.draft.engine = engine;
                        }
                    }
                });
                ui.add_space(4.0);
                // Keep Apply/Revert visible while the model controls scroll on small screens.
                let height = (ui.available_height() - 44.0).max(100.0);
                egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
                    match self.draft.engine {
                        Engine::Fpga => {
                            ui.label("8× chip clock · try P0 with Carry fault folder");
                            ui.horizontal_wrapped(|ui|{
                                for (i,name) in fpga::PROGRAMS.iter().enumerate(){
                                    ui.selectable_value(&mut self.draft.fpga_program,i as u8,*name);
                                }
                            });
                            let mut sync=self.draft.fpga_sync!=0;
                            ui.checkbox(&mut sync,"Hard sync B to A");
                            self.draft.fpga_sync=sync as u8;
                            ui.add_enabled(self.draft.fpga_program!=0, egui::Checkbox::new(&mut self.draft.fpga_rewrite,"ByteBus → LUTs"));
                            if self.draft.fpga_rewrite && self.draft.fpga_program!=0 {
                                ui.add(egui::Slider::new(&mut self.draft.fpga_bank,0..=5)
                                    .text("LUT input")
                                    .custom_formatter(|n,_| if n==0. { "Routed bus".into() } else {
                                        format!("Muse {} · {}", n, crate::muse_ui::bank(n as u8))
                                    }));
                            }
                            if self.draft.fpga_program==0 {ui.small("Super NCO uses dedicated adders only.");}
                            for (label,value) in fpga::LABELS.iter().zip(&mut self.draft.fpga_values){
                                ui.add(egui::Slider::new(value,0.0..=1.0).text(*label));
                            }
                        }
                        Engine::Scanned => {
                            ui.label("128 nodes · note pitch sets scan rate · bow follows gate");
                            ui.horizontal_wrapped(|ui| {
                                for (i,name) in scanned::MESHES.iter().enumerate() {
                                    ui.selectable_value(&mut self.draft.scan_mesh, i as u8, *name);
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                for (i,name) in scanned::PATHS.iter().enumerate() {
                                    ui.selectable_value(&mut self.draft.scan_path, i as u8, *name);
                                }
                            });
                            ui.small("Scan warp affects Figure eight and Lissajous. Strike and width apply on the next note.");
                            for (label,value) in scanned::LABELS.iter().zip(&mut self.draft.scan_values) {
                                control(ui,label,value,0.0..=1.0);
                            }
                            control(ui,"Macro depth",&mut self.draft.macro_depth,0.0..=1.0);
                        }
                        Engine::Fof => draw_fof(ui, &mut self.draft, lane),
                        Engine::Classic => {
                            crate::audio_widgets::section_card(ui, "Classic ElectroPerc", crate::ui_style::ACCENT_CYAN, |ui| {
                                ui.label("The original four-mode ElectroPerc voice. Existing projects select this model by default.");
                            });
                        }
                        Engine::BesselMembrane => {
                            ui.label(
                                egui::RichText::new("Compact eight-mode modal membrane with snare wires and cylindrical shell cavity (mono before mixer pan).")
                                    .small()
                                    .color(crate::ui_style::TEXT_MUTED),
                            );
                            ui.add_space(4.0);
                            draw_membrane_editor(ui, &mut self.draft.membrane, &mut self.draft.macro_depth, true);
                        }
                        Engine::BeaterImpulse => {
                            ui.label(
                                egui::RichText::new("Phase-reset transient algebra driving a two-mode resonant body (mono before mixer pan).")
                                    .small()
                                    .color(crate::ui_style::TEXT_MUTED),
                            );
                            ui.add_space(4.0);
                            draw_beater_editor(ui, &mut self.draft.beater, &mut self.draft.macro_depth, true);
                        }
                    }
                });
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    let valid = self.draft.is_valid();
                    ui.add_enabled_ui(valid, |ui| {
                        if crate::audio_widgets::accent_button(
                            ui,
                            "Apply to lane",
                            true,
                            crate::ui_style::ACCENT_EMERALD_BG,
                            crate::ui_style::ACCENT_EMERALD,
                            crate::ui_style::ACCENT_EMERALD,
                        )
                        .clicked()
                        {
                            settings.lanes[lane] = self.draft;
                            committed = true;
                        }
                    });
                    if ui.button("Revert").clicked() { self.draft = settings.lanes[lane]; }
                    ui.small("Edits take effect when applied.");
                });
            });
        self.open = open;
        committed
    }
}

pub fn fof_readout(ui: &mut egui::Ui, lane: LanePercSettings, knobs: &[f32; 8]) {
    if lane.engine != Engine::Fof { return; }
    let values = lane.formants().mapped(knobs, lane.macro_depth);
    ui.small(format!("F1 {:.0} Hz   F2 {:.0} Hz   F3 {:.0} Hz", values[0], values[1], values[2]));
    ui.small(format!("Width {:.0} Hz   Decay {:.2} s", values[6], values[7]));
}

fn draw_fof(ui: &mut egui::Ui, lane: &mut LanePercSettings, index: usize) {
    ui.checkbox(&mut lane.fof_long, "Long grains · up to eight layers");
    ui.checkbox(&mut lane.fof_morph, "P6 vowel morph · Ah – Ee – Oo");
    if lane.fof_morph {
        ui.small("P6 sweeps all three centers. P0–P2 trim them independently. Set bandwidth below.");
    }
    let src = lane.fof_source;
    egui::ComboBox::from_label("Exciter")
        .selected_text(if src == 0 { "Membrane".to_string() } else { format!("Lane {src}") })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut lane.fof_source, 0, "Membrane");
            for i in 0..NUM_LANES {
                if i != index {
                    ui.selectable_value(&mut lane.fof_source, (i+1) as u8, format!("Lane {}", i+1));
                }
            }
        });
    if lane.fof_source != 0 {
        control(ui, "External mix", &mut lane.fof_blend, 0.0..=1.0);
        ui.checkbox(&mut lane.fof_match_input, "Match exciter level")
            .on_hover_text("Trim loud sources before input gain. Quiet mesh tails are never boosted.");
        control(ui, "Input gain", &mut lane.fof_gain, 0.0..=64.0);
        ui.small("Pre-fader input after Modular Studio. Lower the source fader to hear only the formants.");
    }
    ui.horizontal_wrapped(|ui| {
        for (name, centers) in [
            ("Ah", [690., 1150., 2650.]),
            ("Ee", [285., 2300., 3050.]),
            ("Oo", [325., 790., 2350.]),
        ] {
            if ui.small_button(name).on_hover_text("Set the three center frequencies").clicked() {
                lane.fof_values[..3].copy_from_slice(&centers);
            }
        }
    });
    crate::audio_widgets::section_card(ui, "Formants", crate::ui_style::ACCENT_CYAN, |ui| {
        for i in [0, 3, 1, 4, 2, 5, 6, 7] {
            let label = ["F1 · Hz", "F2 · Hz", "F3 · Hz", "F1 level", "F2 level", "F3 level",
                         "Bandwidth · Hz", "Skin decay · s"][i];
            control(ui, label, &mut lane.fof_values[i], fof::LOW[i]..=fof::HIGH[i]);
        }
    });
    control(ui, "Strike radius", &mut lane.fof_radius, 0.0..=0.95);
    control(ui, "Macro depth", &mut lane.macro_depth, 0.0..=1.0);
    ui.small("P0–P2 tune centers. P3–P5 set levels. P7 sets decay at the strike.");
    if !lane.fof_morph { ui.small("P6 sets bandwidth."); }
}

// Compact hardware filled bar with exact value readout; stays strictly inside narrow panes.
fn control(ui: &mut egui::Ui, label: &str, value: &mut f32, range: core::ops::RangeInclusive<f32>) {
    let min = *range.start();
    let max = *range.end();
    ui.push_id(label, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(label)
                    .size(11.5)
                    .color(crate::ui_style::TEXT_MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::DragValue::new(value)
                        .range(range.clone())
                        .clamp_existing_to_range(false)
                        .speed(((max - min) * 0.005).max(0.002))
                        .fixed_decimals(2)
                        .update_while_editing(false),
                );
            });
        });
        let bar_w = ui.available_width().max(32.0);
        crate::audio_widgets::filled_param_bar(
            ui,
            value,
            min,
            max,
            crate::ui_style::ACCENT_AMBER,
            bar_w,
        );
    });
}

fn strike_pad(ui: &mut egui::Ui, m: &mut StoredMembrane) {
    crate::audio_widgets::section_card(ui, "Membrane Strike OLED", crate::ui_style::ACCENT_AMBER, |ui| {
        let side = ui.available_width().min(168.0).max(96.0);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::click_and_drag());
        let center = rect.center();
        let radius = side * 0.43;
        if (response.clicked() || response.dragged()) && radius > 4.0 {
            if let Some(pos) = response.interact_pointer_pos() {
                let delta = pos - center;
                m.strike_radius = (delta.length() / radius).clamp(0.0, 0.95);
                m.strike_azimuth = (delta.y.atan2(delta.x) / TAU).rem_euclid(1.0);
            }
        }
        response.on_hover_text("Drag to choose where the beater strikes. The inner cyan ring marks the (0,2) mode's nodal circle.");

        let painter = ui.painter_at(rect);
        // Recessed OLED well
        painter.rect_filled(rect, 3.0, crate::ui_style::BG_WELL);
        painter.rect_stroke(
            rect,
            3.0,
            egui::Stroke::new(1.0_f32, crate::ui_style::BORDER_STRONG),
            egui::StrokeKind::Inside,
        );
        // Subtle axis crosshairs
        let axis_stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(28, 36, 46));
        painter.line_segment([egui::pos2(rect.left() + 6.0, center.y), egui::pos2(rect.right() - 6.0, center.y)], axis_stroke);
        painter.line_segment([egui::pos2(center.x, rect.top() + 6.0), egui::pos2(center.x, rect.bottom() - 6.0)], axis_stroke);

        // Drumhead body & tension hoop with 8 hardware lugs
        painter.circle_filled(center, radius, egui::Color32::from_rgb(20, 25, 32));
        painter.circle_stroke(center, radius, egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(122, 138, 156)));
        for lug in 0..8 {
            let a = (lug as f32 / 8.0) * TAU;
            let lp = center + egui::vec2(a.cos(), a.sin()) * (radius + 3.0);
            painter.circle_filled(lp, 1.8, egui::Color32::from_rgb(94, 106, 120));
        }
        // (0,2) modal nodal circle + outer rim guide
        painter.circle_stroke(
            center,
            radius * 0.435_65,
            egui::Stroke::new(1.1_f32, egui::Color32::from_rgba_unmultiplied(76, 208, 232, 140)),
        );
        painter.circle_stroke(
            center,
            radius * 0.78,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(120, 140, 160, 45)),
        );
        // Strike vector + glowing amber striker reticle
        let angle = m.strike_azimuth * TAU;
        let hit = center + egui::vec2(angle.cos(), angle.sin()) * (m.strike_radius * radius);
        painter.line_segment(
            [center, hit],
            egui::Stroke::new(1.2_f32, egui::Color32::from_rgba_unmultiplied(242, 174, 68, 150)),
        );
        painter.circle_stroke(
            hit,
            7.5,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(242, 174, 68, 120)),
        );
        painter.circle_filled(hit, 4.2, crate::ui_style::ACCENT_AMBER);
        painter.text(
            rect.left_bottom() + egui::vec2(6.0, -5.0),
            egui::Align2::LEFT_BOTTOM,
            format!("r={:.2}  θ={:.2}", m.strike_radius, m.strike_azimuth),
            egui::FontId::monospace(10.0),
            crate::ui_style::ACCENT_CYAN,
        );
        ui.add_space(4.0);
        control(ui, "Strike radius", &mut m.strike_radius, 0.0..=0.95);
        control(ui, "Strike angle · turns", &mut m.strike_azimuth, 0.0..=1.0);
    });
}

fn membrane_controls(ui: &mut egui::Ui, m: &mut StoredMembrane) {
    crate::audio_widgets::section_card(ui, "Modal Head & Shell", crate::ui_style::ACCENT_CYAN, |ui| {
        let cols_n = if ui.available_width() >= 210.0 { 3 } else { 2 };
        if cols_n == 3 {
            ui.columns(3, |cols| {
                let d = format!("{:.0}%", m.decay * 100.0);
                crate::audio_widgets::rotary_knob(&mut cols[0], "DECAY", &mut m.decay, 0.0, 1.0, 0.5, crate::ui_style::ACCENT_AMBER, &d);
                let t = format!("{:.0}%", m.tension_glide * 100.0);
                crate::audio_widgets::rotary_knob(&mut cols[1], "GLIDE", &mut m.tension_glide, 0.0, 1.0, 0.25, crate::ui_style::ACCENT_AMBER, &t);
                let a = format!("{:.0}%", m.air_cavity * 100.0);
                crate::audio_widgets::rotary_knob(&mut cols[2], "CAVITY", &mut m.air_cavity, 0.0, 1.0, 0.35, crate::ui_style::ACCENT_CYAN, &a);
            });
            ui.columns(3, |cols| {
                let h = format!("{:.0}%", m.beater_hardness * 100.0);
                crate::audio_widgets::rotary_knob(&mut cols[0], "HARDNESS", &mut m.beater_hardness, 0.0, 1.0, 0.5, crate::ui_style::ACCENT_AMBER, &h);
                let r = format!("{:.0}%", m.rim_asymmetry * 100.0);
                crate::audio_widgets::rotary_knob(&mut cols[1], "RIM ASYM", &mut m.rim_asymmetry, 0.0, 1.0, 0.2, crate::ui_style::ACCENT_CYAN, &r);
                let s = format!("{:.0}%", m.snare_wire * 100.0);
                crate::audio_widgets::rotary_knob(&mut cols[2], "SNARE", &mut m.snare_wire, 0.0, 1.0, 0.0, crate::ui_style::ACCENT_CYAN, &s);
            });
        } else {
            for (label, value) in [
                ("Decay", &mut m.decay),
                ("Tension glide", &mut m.tension_glide),
                ("Air cavity", &mut m.air_cavity),
                ("Beater hardness", &mut m.beater_hardness),
                ("Rim asymmetry", &mut m.rim_asymmetry),
                ("Snare wires", &mut m.snare_wire),
            ] {
                control(ui, label, value, 0.0..=1.0);
            }
        }
        ui.add_space(4.0);
        control(ui, "Shell mix", &mut m.shell_mix, 0.0..=1.0);
        control(ui, "Shell depth", &mut m.shell_depth, 0.0..=1.0);
        control(ui, "Shell reflection", &mut m.shell_reflect, -0.92..=0.92);
    });
}

pub fn draw_membrane_editor(
    ui: &mut egui::Ui,
    m: &mut StoredMembrane,
    macro_depth: &mut f32,
    show_macro_depth: bool,
) -> bool {
    let before = (*m, *macro_depth);
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Presets").small().color(crate::ui_style::TEXT_MUTED));
        for preset in MembranePreset::ALL {
            if ui.small_button(preset.label()).clicked() { *m = preset.params().into(); }
        }
    });
    ui.add_space(4.0);
    if ui.available_width() >= 480.0 {
        ui.columns(2, |cols| {
            strike_pad(&mut cols[0], m);
            membrane_controls(&mut cols[1], m);
        });
    } else {
        strike_pad(ui, m);
        ui.add_space(4.0);
        membrane_controls(ui, m);
    }
    ui.add_space(4.0);
    if show_macro_depth {
        control(ui, "Macro depth · lane knobs and step locks", macro_depth, 0.0..=1.0);
    } else {
        control(ui, "Sympathetic input gain", &mut m.sympathetic_gain, 0.0..=1.0);
    }
    (*m, *macro_depth) != before
}

pub fn draw_beater_editor(
    ui: &mut egui::Ui,
    b: &mut StoredBeater,
    macro_depth: &mut f32,
    show_macro_depth: bool,
) -> bool {
    let before = (*b, *macro_depth);
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Presets").small().color(crate::ui_style::TEXT_MUTED));
        for preset in BeaterPreset::ALL {
            if ui.small_button(preset.label()).clicked() { *b = preset.params().into(); }
        }
    });
    ui.add_space(4.0);
    crate::audio_widgets::section_card(ui, "Phase-Reset Exciter Algebra", crate::ui_style::ACCENT_AMBER, |ui| {
        ui.horizontal_wrapped(|ui| {
            for algebra in BeaterAlgebra::ALL {
                ui.selectable_value(&mut b.algebra, algebra.into(), algebra.label());
            }
        });
        let click_ms = BeaterParams::from(*b).click_decay_seconds() * 1000.0;
        ui.add_space(3.0);
        ui.label(
            egui::RichText::new(format!("Transient τ = {click_ms:.2} ms"))
                .monospace()
                .size(11.5)
                .color(crate::ui_style::ACCENT_CYAN),
        );
        if ui.available_width() >= 220.0 {
            ui.columns(4, |cols| {
                let cw = format!("{click_ms:.1}ms");
                crate::audio_widgets::rotary_knob(&mut cols[0], "CLICK", &mut b.click_window, 0.0, 1.0, 0.35, crate::ui_style::ACCENT_CYAN, &cw);
                let ai = format!("{:.0}%", b.alg_index * 100.0);
                crate::audio_widgets::rotary_knob(&mut cols[1], "INDEX", &mut b.alg_index, 0.0, 1.0, 0.5, crate::ui_style::ACCENT_AMBER, &ai);
                let mr = format!("{:.2}", b.mod_ratio);
                crate::audio_widgets::rotary_knob(&mut cols[2], "C:M", &mut b.mod_ratio, 0.0, 1.0, 0.5, crate::ui_style::ACCENT_AMBER, &mr);
                cols[3].add_enabled_ui(b.algebra != StoredAlgebra::CrossRingSync, |ui| {
                    let fb = format!("{:.0}%", b.feedback * 100.0);
                    crate::audio_widgets::rotary_knob(ui, "FDBK", &mut b.feedback, 0.0, 1.0, 0.2, crate::ui_style::ACCENT_AMBER, &fb)
                        .on_hover_text("Hard Sync uses the raw modulator phase, so Feedback has no effect in that algebra.");
                });
            });
        } else {
            control(ui, "Click decay", &mut b.click_window, 0.0..=1.0);
            control(ui, "Algebra index", &mut b.alg_index, 0.0..=1.0);
            control(ui, "C:M ratio", &mut b.mod_ratio, 0.0..=1.0);
            ui.add_enabled_ui(b.algebra != StoredAlgebra::CrossRingSync, |ui| {
                control(ui, "Feedback", &mut b.feedback, 0.0..=1.0);
            });
        }
        if b.algebra == StoredAlgebra::XorPhaseByte {
            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("XOR mask").small().color(crate::ui_style::TEXT_MUTED));
                ui.add(egui::DragValue::new(&mut b.byte_mask).hexadecimal(2, false, true).prefix("0x"));
                for bit in (0..8u8).rev() {
                    let high = (b.byte_mask >> bit) & 1 != 0;
                    if crate::audio_widgets::pad_toggle(
                        ui,
                        &format!("{bit}"),
                        high,
                        crate::ui_style::ACCENT_AMBER_BG,
                        crate::ui_style::ACCENT_AMBER,
                    )
                    .clicked()
                    {
                        b.byte_mask ^= 1 << bit;
                    }
                }
            });
        }
    });
    ui.add_space(4.0);
    crate::audio_widgets::section_card(ui, "Two-Mode Resonant Body", crate::ui_style::ACCENT_CYAN, |ui| {
        if ui.available_width() >= 220.0 {
            ui.columns(4, |cols| {
                let sw = format!("{:.0}%", b.pitch_sweep * 100.0);
                crate::audio_widgets::rotary_knob(&mut cols[0], "SWEEP", &mut b.pitch_sweep, 0.0, 1.0, 0.4, crate::ui_style::ACCENT_CYAN, &sw);
                let bd = format!("{:.0}%", b.body_decay * 100.0);
                crate::audio_widgets::rotary_knob(&mut cols[1], "DECAY", &mut b.body_decay, 0.0, 1.0, 0.5, crate::ui_style::ACCENT_CYAN, &bd);
                let bc = format!("{:.0}%", b.body_character * 100.0);
                crate::audio_widgets::rotary_knob(&mut cols[2], "BODY", &mut b.body_character, 0.0, 1.0, 0.5, crate::ui_style::ACCENT_AMBER, &bc);
                let cm = format!("{:.0}%", b.click_mix * 100.0);
                crate::audio_widgets::rotary_knob(&mut cols[3], "MIX", &mut b.click_mix, 0.0, 1.0, 0.5, crate::ui_style::ACCENT_AMBER, &cm);
            });
        } else {
            for (label, value) in [
                ("Pitch sweep", &mut b.pitch_sweep),
                ("Body decay", &mut b.body_decay),
                ("Body character", &mut b.body_character),
                ("Click/body mix", &mut b.click_mix),
            ] {
                control(ui, label, value, 0.0..=1.0);
            }
        }
    });
    if show_macro_depth {
        ui.add_space(4.0);
        control(ui, "Macro depth · lane knobs and step locks", macro_depth, 0.0..=1.0);
    }
    (*b, *macro_depth) != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exciter_matching_is_opt_in_for_existing_files() {
        let mut json = serde_json::to_value(LanePercSettings::default()).unwrap();
        let new: LanePercSettings = serde_json::from_value(json.clone()).unwrap();
        assert!(new.formants().match_input);
        json.as_object_mut().unwrap().remove("fof_match_input");
        let old: LanePercSettings = serde_json::from_value(json).unwrap();
        assert!(!old.formants().match_input);
    }


    #[test]
    fn old_settings_default_to_classic_and_new_settings_round_trip() {
        let old: PercSettings = serde_json::from_str("{}").unwrap();
        assert!(old.is_default());
        assert!(old.is_valid());
        let mut settings = old;
        settings.test_bessel(0, MembranePreset::TightFieldSnare);
        settings.test_beater(1, BeaterPreset::XorGlitchTick);
        settings.lanes[2].engine = Engine::Fof;
        settings.lanes[2].fof_values[1] = 1760.;
        settings.lanes[2].fof_radius = 0.64;
        settings.lanes[2].fof_morph = true;
        settings.lanes[2].fof_long = true;
        settings.lanes[2].fof_source = 3;
        assert!(!settings.is_valid());
        settings.lanes[2].fof_source = 8;
        assert!(settings.is_valid());
        assert_eq!(settings.lanes[2].spec(MachineKind::ElectroPerc).params[6].name, "Vowel");
        assert!(matches!(settings.lanes[2].runtime(), PercLaneMode::Fof { params, .. } if params.values[1] == 1760.));
        let saved = serde_json::to_string(&settings).unwrap();
        assert_eq!(serde_json::from_str::<PercSettings>(&saved).unwrap(), settings);
        for invalid in [f32::NAN, f32::INFINITY, -0.1, 1.1] {
            let mut bad = settings;
            bad.lanes[2].fof_radius = invalid;
            assert!(!bad.is_valid());
            let mut bad = settings;
            bad.lanes[0].macro_depth = invalid;
            assert!(!bad.is_valid());
            let mut bad = settings;
            bad.lanes[1].beater.feedback = invalid;
            assert!(!bad.is_valid());
        }
        settings.version = 2;
        assert!(!settings.is_valid());
    }

    #[test]
    fn macro_labels_follow_percussion_engine_without_changing_defaults() {
        for engine in [Engine::Classic, Engine::BesselMembrane, Engine::BeaterImpulse, Engine::Fof, Engine::Scanned, Engine::Fpga] {
            let spec = macro_spec(MachineKind::ElectroPerc, engine);
            assert_eq!(spec.default_params(), MachineKind::ElectroPerc.spec().default_params());
            assert_eq!(macro_spec(MachineKind::AcidLead, engine), *MachineKind::AcidLead.spec());
        }
        assert_eq!(macro_spec(MachineKind::ElectroPerc, Engine::BesselMembrane).params[1].name, "Strike radius");
        assert_eq!(macro_spec(MachineKind::ElectroPerc, Engine::BeaterImpulse).params[1].name, "Algebra");
    }

    #[test]
    fn percussion_editors_fit_narrow_panes_without_changing_stored_values() {
        for width in [280.0, 368.0, 548.0] {
            for membrane in [true, false] {
                let ctx = egui::Context::default();
                let mut m: StoredMembrane = MembranePreset::TightFieldSnare.params().into();
                m.strike_radius = 0.95;
                m.strike_azimuth = 1.0;
                m.shell_reflect = -0.92;
                let mut b: StoredBeater = BeaterPreset::XorGlitchTick.params().into();
                b.feedback = 1.0;
                let mut depth = 0.85;
                let before = (m, b, depth);
                for _ in 0..2 {
                    let _ = ctx.run(egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1600.0))),
                        ..Default::default()
                    }, |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let right = ui.max_rect().right();
                            let changed = if membrane {
                                draw_membrane_editor(ui, &mut m, &mut depth, true)
                            } else {
                                draw_beater_editor(ui, &mut b, &mut depth, true)
                            };
                            assert!(!changed);
                            assert!(ui.min_rect().right() <= right + 1.0, "width={width}, membrane={membrane}: {:?}", ui.min_rect());
                        });
                    });
                }
                assert_eq!((m, b, depth), before);
            }
        }
    }
}
