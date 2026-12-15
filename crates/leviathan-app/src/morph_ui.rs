use eframe::egui;
use leviathan_core::control::ControlTarget;
use leviathan_core::morph::{MorphEntry, MAX_MORPH_SNAPSHOTS, MAX_SNAPSHOT_TARGETS};
use leviathan_core::NUM_LANES;
use leviathan_dsp::control::{
    self, INSERT_DEPTH, INSERT_MIX, INSERT_RATE, INSERT_TONE, MASTER_BEND_DECAY,
    MASTER_BEND_FEEDBACK, MASTER_BEND_FREEZE, MASTER_BEND_SHIFT, MASTER_DELAY_SEND, MASTER_SPACE_LEVEL,
    MIXER_DELAY_SEND, MIXER_FX_SEND, MIXER_LEVEL, MIXER_PAN, OPTICAL_GAIN, OPTICAL_SCAN_HZ,
    OPTICAL_SLIT_SPREAD, OPTICAL_SLIT_X, OPTICAL_THRESHOLD, OPTICAL_TONE_HZ,
    RETURN_CENTRE_X, RETURN_CENTRE_Y, RETURN_THRESHOLD_OFFSET, VOICE_MACRO_BASE,
};
use leviathan_dsp::lane_fx::LaneInsert;
use leviathan_dsp::{BenderParams, LaneChannel, LanePatch};
use leviathan_gpu::visual_control::VISUAL_PARAMETERS;

use crate::project::{OpticalReaderSettings, PerformanceMorphSettings, MAX_SNAPSHOT_NAME_CHARS};
use crate::ui_style;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TargetGroup {
    #[default]
    VoiceMacro,
    Mixer,
    LaneInsert,
    Buses,
    Master,
    Optical,
    Visual,
}

impl TargetGroup {
    pub const ALL: [Self; 7] = [
        Self::VoiceMacro,
        Self::Mixer,
        Self::LaneInsert,
        Self::Buses,
        Self::Master,
        Self::Optical,
        Self::Visual,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::VoiceMacro => "Voice Macro",
            Self::Mixer => "Mixer",
            Self::LaneInsert => "Lane FX",
            Self::Buses => "Buses / returns",
            Self::Master => "Master / BEND",
            Self::Optical => "Optical A/V",
            Self::Visual => "Visual",
        }
    }

    pub fn uses_lane(self) -> bool {
        matches!(self, Self::VoiceMacro | Self::Mixer | Self::LaneInsert)
    }

    pub fn parameters(self) -> &'static [(u16, &'static str)] {
        match self {
            Self::VoiceMacro => &[
                (VOICE_MACRO_BASE, "Macro 1"),
                (VOICE_MACRO_BASE + 1, "Macro 2"),
                (VOICE_MACRO_BASE + 2, "Macro 3"),
                (VOICE_MACRO_BASE + 3, "Macro 4"),
                (VOICE_MACRO_BASE + 4, "Macro 5"),
                (VOICE_MACRO_BASE + 5, "Macro 6"),
                (VOICE_MACRO_BASE + 6, "Macro 7"),
                (VOICE_MACRO_BASE + 7, "Macro 8"),
            ],
            Self::Mixer => &[
                (MIXER_LEVEL, "Level"),
                (MIXER_PAN, "Pan"),
                (MIXER_DELAY_SEND, "Delay Send"),
                (MIXER_FX_SEND, "FX Send"),
            ],
            Self::LaneInsert => &[
                (INSERT_MIX, "Insert Mix"),
                (INSERT_RATE, "Insert Rate"),
                (INSERT_DEPTH, "Insert Depth"),
                (INSERT_TONE, "Insert Tone"),
            ],
            Self::Buses => &crate::mix_buses::TARGETS,
            Self::Master => &[
                (MASTER_DELAY_SEND, "Master Delay Send"),
                (MASTER_BEND_SHIFT, "BEND Shift"),
                (MASTER_BEND_FEEDBACK, "BEND Feedback"),
                (MASTER_BEND_DECAY, "BEND Decay"),
                (MASTER_BEND_FREEZE, "BEND Freeze"),
                (MASTER_SPACE_LEVEL, "BEND Space Level"),
            ],
            Self::Optical => &[
                (OPTICAL_GAIN, "Optical Gain"),
                (OPTICAL_SCAN_HZ, "Scan Rate (Hz)"),
                (OPTICAL_TONE_HZ, "Tone (Hz)"),
                (OPTICAL_SLIT_X, "Slit X"),
                (OPTICAL_SLIT_SPREAD, "Slit Spread"),
                (OPTICAL_THRESHOLD, "Threshold"),
                (RETURN_THRESHOLD_OFFSET, "Return · Threshold offset"),
                (RETURN_CENTRE_X, "Return · Centre X"),
                (RETURN_CENTRE_Y, "Return · Centre Y"),
            ],
            Self::Visual => &[
                (1, "Zoom (z_norm)"),
                (2, "Roll (×π rad)"),
                (3, "Feedback"),
                (4, "Red pulse"), (5, "Grid X"), (6, "Grid Y"), (7, "Blue accent"),
                (8, "Field M"), (9, "Field N"), (10, "Byte pattern"),
            ],
        }
    }

    pub fn build_target(self, lane: usize, parameter: u16) -> ControlTarget {
        let lane = (lane.min(NUM_LANES - 1)) as u8;
        match self {
            Self::VoiceMacro => ControlTarget::Voice { lane, parameter },
            Self::Mixer => ControlTarget::Mixer { lane, parameter },
            Self::LaneInsert => ControlTarget::LaneInsert { lane, parameter },
            Self::Buses | Self::Master => ControlTarget::Master { parameter },
            Self::Optical => ControlTarget::Optical { parameter },
            Self::Visual => ControlTarget::Visual { parameter },
        }
    }
}

pub struct LiveMorphSnapshot<'a> {
    pub lane_patches: &'a [LanePatch; NUM_LANES],
    pub cz: &'a crate::cz_ui::CzSettings,
    pub lane_channels: [LaneChannel; NUM_LANES],
    pub lane_inserts: &'a [LaneInsert; NUM_LANES],
    pub mixer_eq: leviathan_dsp::eq::MixerEq,
    pub mixer_drive: leviathan_dsp::drive::MixerDrive,
    pub buses: leviathan_dsp::buses::Automation,
    pub master_send: f32,
    pub space_level: f32,
    pub bender_params: BenderParams,
    pub optical: OpticalReaderSettings,
    pub shader_return_centre: [f32; 2],
    pub visual: leviathan_gpu::VisualUniforms,
}

impl LiveMorphSnapshot<'_> {
    pub fn current_value(&self, target: ControlTarget) -> f32 {
        match target {
            ControlTarget::Voice { lane, parameter } => {
                if self.lane_patches.get(usize::from(lane)).is_some_and(|patch|
                    patch.machine == leviathan_dsp::MachineKind::CzPhaseDist) {
                    if let Some(base) = self.cz.extensions.get(usize::from(lane))
                        .and_then(|settings| leviathan_dsp::control::cz_lane_parameter_base(&settings.runtime(), parameter)) {
                        return base;
                    }
                }
                let idx = usize::from(parameter.saturating_sub(VOICE_MACRO_BASE));
                self.lane_patches
                    .get(usize::from(lane))
                    .and_then(|patch| patch.params.get(idx))
                    .copied()
                    .unwrap_or(0.5)
            }
            ControlTarget::Mixer { lane, parameter } => {
                let ch = self
                    .lane_channels
                    .get(usize::from(lane))
                    .copied()
                    .unwrap_or(LaneChannel {
                        level: 1.0,
                        pan: 0.0,
                        delay_send: 0.0,
                        fx_send: 0.0,
                    });
                match parameter {
                    MIXER_LEVEL => ch.level,
                    MIXER_PAN => ch.pan,
                    MIXER_DELAY_SEND => ch.delay_send,
                    MIXER_FX_SEND => ch.fx_send,
                    0x860..=0x862 => self.mixer_drive.lanes.get(usize::from(lane))
                        .and_then(|drive| drive.parameter(parameter - 0x860)).unwrap_or(0.0),
                    _ => self.mixer_eq.lanes.get(usize::from(lane))
                        .and_then(|eq| eq.parameter(parameter)).unwrap_or(0.0),
                }
            }
            ControlTarget::LaneInsert { lane, parameter } => {
                let ins = self
                    .lane_inserts
                    .get(usize::from(lane))
                    .copied()
                    .unwrap_or_default();
                match parameter {
                    INSERT_MIX => ins.mix,
                    INSERT_RATE => ins.rate,
                    INSERT_DEPTH => ins.depth,
                    INSERT_TONE => ins.tone,
                    _ => 0.5,
                }
            }
            ControlTarget::Master { parameter } => match parameter {
                MASTER_DELAY_SEND => self.master_send,
                MASTER_SPACE_LEVEL => self.space_level,
                MASTER_BEND_SHIFT => self.bender_params.shift_norm,
                MASTER_BEND_FEEDBACK => self.bender_params.feedback,
                MASTER_BEND_DECAY => self.bender_params.decay,
                MASTER_BEND_FREEZE => if self.bender_params.freeze { 1.0 } else { 0.0 },
                0x860..=0x862 => self.mixer_drive.master.parameter(parameter - 0x860).unwrap_or(0.0),
                0x870..=0x872 => self.mixer_drive.echo.parameter(parameter - 0x870).unwrap_or(0.0),
                _ => match leviathan_dsp::buses::parameter_index(parameter) {
                    Some(i) => self.buses[i],
                    None => self.mixer_eq.master.parameter(parameter).unwrap_or(0.0),
                },
            },
            ControlTarget::Optical { parameter } => match parameter {
                OPTICAL_GAIN => self.optical.gain,
                OPTICAL_SCAN_HZ => self.optical.scan_hz,
                OPTICAL_TONE_HZ => self.optical.tone_hz,
                OPTICAL_SLIT_X => self.optical.slit_x,
                OPTICAL_SLIT_SPREAD => self.optical.slit_spread,
                OPTICAL_THRESHOLD => self.optical.threshold,
                RETURN_THRESHOLD_OFFSET => 0.0,
                RETURN_CENTRE_X => self.shader_return_centre[0],
                RETURN_CENTRE_Y => self.shader_return_centre[1],
                _ => 0.5,
            },
            ControlTarget::Visual { parameter } => match parameter {
                1 => self.visual.z_norm,
                2 => self.visual.roll_rad / std::f32::consts::PI,
                3 => self.visual.feedback_norm,
                4..=7 => self.visual.gate_energy[usize::from(parameter-4)],
                8..=9 => self.visual.pitch_norm[usize::from(parameter-8)].clamp(-5.0,5.0),
                10 => self.visual.byte_mask as f32,
                _ => 0.0,
            },
            _ => target_bounds(target).2,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MorphUiActions {
    pub bank_changed: bool,
    pub value_changed: bool,
    pub pair_changed: bool,
    pub midi_cc_changed: bool,
}

impl MorphUiActions {
    pub fn merge(&mut self, other: Self) {
        self.bank_changed |= other.bank_changed;
        self.value_changed |= other.value_changed;
        self.pair_changed |= other.pair_changed;
        self.midi_cc_changed |= other.midi_cc_changed;
    }
}

pub struct MorphUiState {
    pub open: bool,
    pub selected_snapshot: usize,
    pub picker_group: TargetGroup,
    pub picker_lane: usize,
    pub picker_param: u16,
}

impl Default for MorphUiState {
    fn default() -> Self {
        Self {
            open: false,
            selected_snapshot: 1,
            picker_group: TargetGroup::VoiceMacro,
            picker_lane: 0,
            picker_param: VOICE_MACRO_BASE,
        }
    }
}

impl MorphUiState {
    /// Always-visible compact crossfader strip rendered in `workspace_bar`.
    pub fn draw_toolbar_strip(
        &mut self,
        ui: &mut egui::Ui,
        settings: &mut PerformanceMorphSettings,
        effective_morph: f32,
    ) -> MorphUiActions {
        let mut actions = MorphUiActions::default();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let a_idx = usize::from(settings.active_a).min(MAX_MORPH_SNAPSHOTS - 1);
            let b_idx = usize::from(settings.active_b).min(MAX_MORPH_SNAPSHOTS - 1);

            egui::ComboBox::from_id_salt("morph_bar_a")
                .width(54.0)
                .selected_text(
                    egui::RichText::new(format!("A:S{}", a_idx + 1))
                        .color(ui_style::ACCENT_CYAN)
                        .strong(),
                )
                .show_ui(ui, |ui| {
                    for i in 0..MAX_MORPH_SNAPSHOTS {
                        let label = settings.snapshot_label(i);
                        if ui
                            .selectable_value(&mut settings.active_a, i as u8, label)
                            .changed()
                        {
                            actions.pair_changed = true;
                        }
                    }
                });

            let automated = (effective_morph - settings.live_morph).abs() > 0.01;
            let slider_color = if automated {
                ui_style::ACCENT_AMBER
            } else {
                ui_style::ACCENT_CYAN
            };
            ui.scope(|ui| {
                ui.style_mut().spacing.slider_width = 78.0;
                ui.visuals_mut().selection.bg_fill = slider_color;
                let resp = ui.add(
                    egui::Slider::new(&mut settings.live_morph, 0.0..=1.0)
                        .show_value(false),
                );
                if resp.changed() {
                    actions.value_changed = true;
                }
                let tip = if automated {
                    format!(
                        "Performance Morph A↔B (live {:.0}%, timeline {:.0}%)",
                        settings.live_morph * 100.0,
                        effective_morph * 100.0,
                    )
                } else {
                    format!(
                        "Performance Morph A↔B ({:.0}%): drag to crossfade Snapshot A → B",
                        settings.live_morph * 100.0,
                    )
                };
                resp.on_hover_text(tip);
            });

            egui::ComboBox::from_id_salt("morph_bar_b")
                .width(54.0)
                .selected_text(
                    egui::RichText::new(format!("B:S{}", b_idx + 1))
                        .color(ui_style::ACCENT_AMBER)
                        .strong(),
                )
                .show_ui(ui, |ui| {
                    for i in 0..MAX_MORPH_SNAPSHOTS {
                        let label = settings.snapshot_label(i);
                        if ui
                            .selectable_value(&mut settings.active_b, i as u8, label)
                            .changed()
                        {
                            actions.pair_changed = true;
                        }
                    }
                });

            let active_count =
                settings.snapshots[a_idx].entries.len() + settings.snapshots[b_idx].entries.len();
            let btn_text = if active_count > 0 {
                format!("Morph ({active_count})")
            } else {
                "Morph".to_string()
            };
            if ui.selectable_label(self.open, btn_text).clicked() {
                self.open = !self.open;
            }
        });
        actions
    }

    /// Floating Snapshot Editor window (`Performance Morph`).
    pub fn draw_editor_window(
        &mut self,
        ctx: &egui::Context,
        settings: &mut PerformanceMorphSettings,
        effective_morph: f32,
        live: &LiveMorphSnapshot<'_>,
    ) -> MorphUiActions {
        let mut actions = MorphUiActions::default();
        if !self.open {
            return actions;
        }
        let mut open = self.open;
        egui::Window::new("Performance Morph")
            .id(egui::Id::new("performance_morph_window"))
            .open(&mut open)
            .resizable(true)
            .default_width(540.0)
            .default_height(460.0)
            .show(ctx, |ui| {
                actions.merge(self.draw_editor_contents(ui, settings, effective_morph, live));
            });
        self.open = open;
        actions
    }

    fn draw_editor_contents(
        &mut self,
        ui: &mut egui::Ui,
        settings: &mut PerformanceMorphSettings,
        effective_morph: f32,
        live: &LiveMorphSnapshot<'_>,
    ) -> MorphUiActions {
        let mut actions = MorphUiActions::default();
        self.selected_snapshot = self.selected_snapshot.min(MAX_MORPH_SNAPSHOTS - 1);

        // 1. Live Crossfader + MIDI CC section
        crate::audio_widgets::section_card(ui, "Crossfader (A ↔ B)", ui_style::ACCENT_CYAN, |ui| {
            let a_idx = usize::from(settings.active_a).min(MAX_MORPH_SNAPSHOTS - 1);
            let b_idx = usize::from(settings.active_b).min(MAX_MORPH_SNAPSHOTS - 1);
            ui.horizontal(|ui| {
                ui.colored_label(
                    ui_style::ACCENT_CYAN,
                    format!("A: {}", settings.snapshot_label(a_idx)),
                );
                ui.scope(|ui| {
                    ui.style_mut().spacing.slider_width = (ui.available_width() - 220.0).max(120.0);
                    if ui
                        .add(
                            egui::Slider::new(&mut settings.live_morph, 0.0..=1.0)
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                        )
                        .changed()
                    {
                        actions.value_changed = true;
                    }
                });
                ui.colored_label(
                    ui_style::ACCENT_AMBER,
                    format!("B: {}", settings.snapshot_label(b_idx)),
                );
            });

            ui.horizontal_wrapped(|ui| {
                let automated = (effective_morph - settings.live_morph).abs() > 0.01;
                if automated {
                    ui.colored_label(
                        ui_style::ACCENT_AMBER,
                        format!("Timeline override active: {:.0}%", effective_morph * 100.0),
                    );
                    ui.separator();
                }
                ui.label("MIDI CC:");
                let mut cc_enabled = settings.midi_cc.is_some();
                if ui.checkbox(&mut cc_enabled, "").changed() {
                    settings.midi_cc = cc_enabled.then_some(1);
                    actions.midi_cc_changed = true;
                }
                if let Some(cc) = &mut settings.midi_cc {
                    if ui
                        .add(egui::DragValue::new(cc).range(0..=127).prefix("CC "))
                        .changed()
                    {
                        actions.midi_cc_changed = true;
                    }
                } else {
                    ui.weak("Unbound");
                }
            });
        });

        ui.add_space(4.0);

        // 2. Snapshot bank selector (S1..S8)
        ui.horizontal_wrapped(|ui| {
            for i in 0..MAX_MORPH_SNAPSHOTS {
                let count = settings.snapshots[i].entries.len();
                let is_a = usize::from(settings.active_a) == i;
                let is_b = usize::from(settings.active_b) == i;
                let tag = match (is_a, is_b) {
                    (true, true) => " [A/B]",
                    (true, false) => " [A]",
                    (false, true) => " [B]",
                    (false, false) => "",
                };
                let label = if count > 0 {
                    format!("S{}{tag} ({count})", i + 1)
                } else {
                    format!("S{}{tag}", i + 1)
                };
                if ui
                    .selectable_label(self.selected_snapshot == i, label)
                    .clicked()
                {
                    self.selected_snapshot = i;
                }
            }
        });

        ui.add_space(4.0);

        // 3. Selected Snapshot controls + Quick Capture
        let sel = self.selected_snapshot;
        crate::audio_widgets::section_card(
            ui,
            &format!("Editing Snapshot S{}", sel + 1),
            ui_style::ACCENT_AMBER,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Name:");
                    let name = &mut settings.snapshots[sel].name;
                    if ui
                        .add(
                            egui::TextEdit::singleline(name)
                                .desired_width(130.0)
                                .char_limit(MAX_SNAPSHOT_NAME_CHARS)
                                .hint_text("e.g. Dub Throw"),
                        )
                        .changed()
                    {
                        // Name is UI/JSON metadata only; no RT audio rebuild needed.
                    }
                    if ui.button("Assign A").clicked() {
                        settings.active_a = sel as u8;
                        actions.pair_changed = true;
                    }
                    if ui.button("Assign B").clicked() {
                        settings.active_b = sel as u8;
                        actions.pair_changed = true;
                    }
                    if ui.button("Clear").clicked() && !settings.snapshots[sel].entries.is_empty() {
                        settings.snapshots[sel].entries.clear();
                        actions.bank_changed = true;
                    }
                });

                ui.horizontal_wrapped(|ui| {
                    ui.small("Capture live → snapshot:");
                    if ui
                        .small_button(format!("Lane {}", self.picker_lane + 1))
                        .on_hover_text("Capture current lane macros, mixer, and insert into this snapshot")
                        .clicked()
                    {
                        capture_lane_into(
                            &mut settings.snapshots[sel].entries,
                            self.picker_lane,
                            live,
                        );
                        actions.bank_changed = true;
                    }
                    if ui
                        .small_button("Master / BEND")
                        .on_hover_text("Capture current Master delay send and BEND parameters")
                        .clicked()
                    {
                        capture_master_into(&mut settings.snapshots[sel].entries, live);
                        actions.bank_changed = true;
                    }
                    if ui
                        .small_button("Visual / Optical")
                        .on_hover_text("Capture all ten visual controls and Optical A/V parameters")
                        .clicked()
                    {
                        capture_visual_optical_into(&mut settings.snapshots[sel].entries, live);
                        actions.bank_changed = true;
                    }
                });

                ui.separator();

                // 4. Grouped Destination Picker
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("morph_pick_group")
                        .width(110.0)
                        .selected_text(self.picker_group.label())
                        .show_ui(ui, |ui| {
                            for group in TargetGroup::ALL {
                                if ui
                                    .selectable_value(&mut self.picker_group, group, group.label())
                                    .changed()
                                {
                                    self.picker_param = group.parameters()[0].0;
                                }
                            }
                        });

                    if self.picker_group.uses_lane() {
                        egui::ComboBox::from_id_salt("morph_pick_lane")
                            .width(56.0)
                            .selected_text(format!("L{}", self.picker_lane + 1))
                            .show_ui(ui, |ui| {
                                for lane in 0..NUM_LANES {
                                    let machine = live.lane_patches[lane].machine.short_name();
                                    ui.selectable_value(
                                        &mut self.picker_lane,
                                        lane,
                                        format!("L{} {machine}", lane + 1),
                                    );
                                }
                            });
                    }

                    let params = self.picker_group.parameters();
                    if !params.iter().any(|(id, _)| *id == self.picker_param) {
                        self.picker_param = params[0].0;
                    }
                    let param_label = params
                        .iter()
                        .find(|(id, _)| *id == self.picker_param)
                        .map(|(_, name)| *name)
                        .unwrap_or("Param");
                    egui::ComboBox::from_id_salt("morph_pick_param")
                        .width(135.0)
                        .selected_text(param_label)
                        .show_ui(ui, |ui| {
                            for &(id, name) in params {
                                ui.selectable_value(&mut self.picker_param, id, name);
                            }
                        });

                    let candidate = self
                        .picker_group
                        .build_target(self.picker_lane, self.picker_param);
                    let entries = &mut settings.snapshots[sel].entries;
                    let already = entries.iter().any(|e| e.target == candidate);
                    let full = entries.len() >= MAX_SNAPSHOT_TARGETS;
                    let can_add = !already && !full;
                    if ui
                        .add_enabled(can_add, egui::Button::new("+ Add"))
                        .on_disabled_hover_text(if already {
                            "Target already assigned in this snapshot"
                        } else {
                            "Snapshot limit (32 targets) reached"
                        })
                        .clicked()
                    {
                        let (min, max, _) = target_bounds(candidate);
                        let value = live.current_value(candidate).clamp(min, max);
                        entries.push(MorphEntry {
                            target: candidate,
                            value,
                            depth: 1.0,
                        });
                        actions.bank_changed = true;
                    }
                    ui.weak(format!("{}/{MAX_SNAPSHOT_TARGETS}", entries.len()));
                });

                ui.add_space(4.0);

                // 5. Assigned Entries List
                let mut remove_idx = None;
                let entries = &mut settings.snapshots[sel].entries;
                if entries.is_empty() {
                    ui.weak("No targets assigned. Add a parameter above or capture live state.");
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(210.0)
                        .show(ui, |ui| {
                            for (idx, entry) in entries.iter_mut().enumerate() {
                                let (min, max, _) = target_bounds(entry.target);
                                let label = describe_target(entry.target, live.lane_patches);
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [165.0, 18.0],
                                        egui::Label::new(label).truncate(),
                                    );
                                    ui.scope(|ui| {
                                        ui.style_mut().spacing.slider_width = 115.0;
                                        if ui
                                            .add(
                                                egui::Slider::new(&mut entry.value, min..=max)
                                                    .max_decimals(2),
                                            )
                                            .changed()
                                        {
                                            actions.bank_changed = true;
                                        }
                                    });
                                    ui.label("D:");
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut entry.depth)
                                                .range(0.0..=1.0)
                                                .speed(0.01)
                                                .custom_formatter(|v, _| {
                                                    format!("{:.0}%", v * 100.0)
                                                }),
                                        )
                                        .changed()
                                    {
                                        actions.bank_changed = true;
                                    }
                                    if ui.small_button("×").clicked() {
                                        remove_idx = Some(idx);
                                    }
                                });
                            }
                        });
                }
                if let Some(idx) = remove_idx {
                    entries.remove(idx);
                    actions.bank_changed = true;
                }
            },
        );

        actions
    }
}

pub fn target_bounds(target: ControlTarget) -> (f32, f32, f32) {
    let parameter = target.parameter();
    match target {
        ControlTarget::Visual { .. } => VISUAL_PARAMETERS
            .iter()
            .find(|d| d.id == parameter)
            .map(|d| (d.min, d.max, 0.5 * (d.min + d.max)))
            .unwrap_or((0.0, 1.0, 0.0)),
        _ => control::parameter_descriptor(parameter)
            .map(|d| (d.min, d.max, d.default))
            .unwrap_or((0.0, 1.0, 0.5)),
    }
}

pub fn describe_target(target: ControlTarget, lane_patches: &[LanePatch; NUM_LANES]) -> String {
    let lane_tag = |lane: u8| {
        let idx = usize::from(lane).min(NUM_LANES - 1);
        format!("L{} {}", idx + 1, lane_patches[idx].machine.short_name())
    };
    let param_name = |id: u16| {
        control::parameter_descriptor(id)
            .map(|d| d.name)
            .unwrap_or("Param")
    };
    match target {
        ControlTarget::Voice { lane, parameter } => {
            format!("{} · {}", lane_tag(lane), param_name(parameter))
        }
        ControlTarget::Mixer { lane, parameter } => {
            format!("{} · {}", lane_tag(lane), param_name(parameter))
        }
        ControlTarget::LaneInsert { lane, parameter } => {
            format!("{} · {}", lane_tag(lane), param_name(parameter))
        }
        ControlTarget::Master { parameter } if leviathan_dsp::buses::parameter_index(parameter).is_some() =>
            format!("Buses / returns · {}", param_name(parameter)),
        ControlTarget::Master { parameter } => format!("Master · {}", param_name(parameter)),
        ControlTarget::Optical { parameter } => format!("Optical · {}", param_name(parameter)),
        ControlTarget::Visual { parameter } => {
            let name = VISUAL_PARAMETERS
                .iter()
                .find(|d| d.id == parameter)
                .map(|d| d.label)
                .unwrap_or("Visual");
            format!("Visual · {name}")
        }
        ControlTarget::Patch { node, parameter } => {
            format!("Patch #{node} · {}", param_name(parameter))
        }
        ControlTarget::Performance { parameter } => {
            format!("Perf · {}", param_name(parameter))
        }
        ControlTarget::None => "None".to_string(),
    }
}

fn upsert_entry(entries: &mut Vec<MorphEntry>, target: ControlTarget, value: f32) {
    let (min, max, _) = target_bounds(target);
    let clamped = if value.is_finite() {
        value.clamp(min, max)
    } else {
        min
    };
    if let Some(existing) = entries.iter_mut().find(|e| e.target == target) {
        existing.value = clamped;
        if existing.depth <= 0.0 {
            existing.depth = 1.0;
        }
    } else if entries.len() < MAX_SNAPSHOT_TARGETS {
        entries.push(MorphEntry {
            target,
            value: clamped,
            depth: 1.0,
        });
    }
}

pub fn capture_lane_into(
    entries: &mut Vec<MorphEntry>,
    lane: usize,
    live: &LiveMorphSnapshot<'_>,
) {
    let lane_u8 = lane.min(NUM_LANES - 1) as u8;
    // Capture first 4 macros, mixer channel, and insert mix/rate/depth.
    for idx in 0..4u16 {
        let target = ControlTarget::Voice {
            lane: lane_u8,
            parameter: VOICE_MACRO_BASE + idx,
        };
        upsert_entry(entries, target, live.current_value(target));
    }
    if live.lane_patches[usize::from(lane_u8)].machine == leviathan_dsp::MachineKind::CzPhaseDist {
        let config = live.cz.extensions[usize::from(lane_u8)].runtime();
        for parameter in [0xC02, 0xC06, 0xC07, 0xC08, 0xC30, 0xC31] {
            if let Some(base) = leviathan_dsp::control::cz_lane_parameter_base(&config, parameter) {
                upsert_entry(entries, ControlTarget::Voice { lane: lane_u8, parameter }, base);
            }
        }
    }
    for param in [MIXER_LEVEL, MIXER_PAN, MIXER_DELAY_SEND, MIXER_FX_SEND] {
        let target = ControlTarget::Mixer { lane: lane_u8, parameter: param };
        upsert_entry(entries, target, live.current_value(target));
    }
    for param in [INSERT_MIX, INSERT_RATE, INSERT_DEPTH] {
        let target = ControlTarget::LaneInsert { lane: lane_u8, parameter: param };
        upsert_entry(entries, target, live.current_value(target));
    }
}

pub fn capture_master_into(entries: &mut Vec<MorphEntry>, live: &LiveMorphSnapshot<'_>) {
    for param in [
        MASTER_DELAY_SEND,
        MASTER_BEND_SHIFT,
        MASTER_BEND_FEEDBACK,
        MASTER_BEND_DECAY,
        MASTER_BEND_FREEZE,
        MASTER_SPACE_LEVEL,
    ] {
        let target = ControlTarget::Master { parameter: param };
        upsert_entry(entries, target, live.current_value(target));
    }
}

pub fn capture_visual_optical_into(entries: &mut Vec<MorphEntry>, live: &LiveMorphSnapshot<'_>) {
    for param in 1u16..=10 {
        let target = ControlTarget::Visual { parameter: param };
        upsert_entry(entries, target, live.current_value(target));
    }
    for param in [
        OPTICAL_GAIN,
        OPTICAL_SCAN_HZ,
        OPTICAL_TONE_HZ,
        OPTICAL_SLIT_X,
        OPTICAL_SLIT_SPREAD,
        OPTICAL_THRESHOLD,
        RETURN_THRESHOLD_OFFSET,
        RETURN_CENTRE_X,
        RETURN_CENTRE_Y,
    ] {
        let target = ControlTarget::Optical { parameter: param };
        upsert_entry(entries, target, live.current_value(target));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cz5000_morph_capture_uses_authored_enabled_lane_values() {
        let mut patches = leviathan_dsp::default_lane_patches();
        patches[0] = LanePatch::for_machine(leviathan_dsp::MachineKind::CzPhaseDist);
        let inserts = [LaneInsert::default(); NUM_LANES];
        let mut cz = crate::cz_ui::CzSettings::default();
        cz.extensions[0].enabled = true;
        cz.extensions[0].tone_mix = true;
        cz.extensions[0].tone_b_detune_cents = -9.0;
        cz.extensions[0].tone_b_mix = 0.375;
        cz.extensions[0].macro_depth = 0.625;
        cz.extensions[0].chorus.0 = leviathan_dsp::mn3209_chorus::ChorusPreset::CzSliderHalf.params();
        let live = LiveMorphSnapshot {
            buses: leviathan_dsp::buses::Settings::default().automation(),
            lane_patches: &patches, cz: &cz,
            lane_channels: crate::lane_mix::LaneMix::default().dsp_channels(),
            lane_inserts: &inserts, mixer_eq: Default::default(), mixer_drive: Default::default(),
            master_send: 0.0, space_level: 1.0, bender_params: Default::default(),
            optical: Default::default(), shader_return_centre: [0.5, 0.5],
            visual: Default::default(),
        };
        let mut entries = Vec::new();
        capture_lane_into(&mut entries, 0, &live);
        for parameter in [0xC02, 0xC06, 0xC07, 0xC08, 0xC30, 0xC31] {
            let target = ControlTarget::Voice { lane: 0, parameter };
            let authored = leviathan_dsp::control::cz_lane_parameter_base(&cz.extensions[0].runtime(), parameter).unwrap();
            assert_eq!(live.current_value(target), authored);
            assert_eq!(entries.iter().find(|entry| entry.target == target).unwrap().value, authored);
        }
        let mut disabled = cz;
        disabled.extensions[0].enabled = false;
        let live = LiveMorphSnapshot { cz: &disabled, ..live };
        entries.clear();
        capture_lane_into(&mut entries, 0, &live);
        assert!(!entries.iter().any(|entry| matches!(entry.target,
            ControlTarget::Voice { parameter: 0xC00..=0xCFF, .. })));
    }

    #[test]
    fn capturing_and_recalling_visual_roll_preserves_the_live_angle() {
        let patches = leviathan_dsp::default_lane_patches();
        let inserts = [LaneInsert::default(); NUM_LANES];
        for roll_v in [-5.0, -2.5, -0.5, 0.5, 2.5, 5.0] {
            let cv = leviathan_core::CvFrame { roll_v, ..Default::default() };
            let original = leviathan_gpu::VisualUniforms::from_cv(&cv, 0, 640, 480);
            let live = LiveMorphSnapshot {
                buses: leviathan_dsp::buses::Settings::default().automation(),
                lane_patches: &patches,
                cz: &Default::default(),
                lane_channels: crate::lane_mix::LaneMix::default().dsp_channels(),
                lane_inserts: &inserts,
            mixer_eq: Default::default(),
            mixer_drive: Default::default(),
                master_send: 0.0,
                space_level: 1.0,
                bender_params: BenderParams::default(),
                optical: OpticalReaderSettings::default(),
                shader_return_centre: [0.5, 0.5],
                visual: original,
            };
            let mut settings = PerformanceMorphSettings::default();
            capture_visual_optical_into(&mut settings.snapshots[1].entries, &live);
            assert!(settings.is_valid());
            let mut recalled = original;
            leviathan_gpu::visual_control::apply_morph(&mut recalled, &settings.to_bank(), 1.0);
            assert!((recalled.roll_rad - original.roll_rad).abs() < 1e-6,
                "roll_v={roll_v}: captured {} rad, recalled {} rad", original.roll_rad, recalled.roll_rad);
        }
    }

    #[test]
    fn capture_helpers_populate_valid_unique_entries_within_bounds() {
        let patches = leviathan_dsp::default_lane_patches();
        let inserts = [LaneInsert::default(); NUM_LANES];
        let live = LiveMorphSnapshot {
            buses: leviathan_dsp::buses::Settings::default().automation(),
            lane_patches: &patches,
            cz: &Default::default(),
            lane_channels: [LaneChannel {
                level: 1.0,
                pan: 0.0,
                delay_send: 0.0,
                fx_send: 0.0,
            }; NUM_LANES],
            lane_inserts: &inserts,
            mixer_eq: Default::default(),
            mixer_drive: Default::default(),
            master_send: 0.4,
            space_level: 1.0,
            bender_params: BenderParams::default(),
            optical: OpticalReaderSettings::default(),
            shader_return_centre: [0.5, 0.5],
            visual: leviathan_gpu::VisualUniforms { z_norm: 0.3, roll_rad: 0.2, feedback_norm: 0.7, ..Default::default() },
        };
        let mut settings = PerformanceMorphSettings::default();
        capture_lane_into(&mut settings.snapshots[0].entries, 0, &live);
        capture_master_into(&mut settings.snapshots[0].entries, &live);
        capture_visual_optical_into(&mut settings.snapshots[0].entries, &live);
        assert!(settings.is_valid(), "captured snapshot must pass project validation");
        assert!(settings.snapshots[0].entries.len() <= MAX_SNAPSHOT_TARGETS);
        assert!(
            describe_target(
                ControlTarget::Master { parameter: MASTER_BEND_SHIFT },
                &patches
            )
            .contains("BEND")
        );
    }
}
