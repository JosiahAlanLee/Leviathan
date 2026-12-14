//! ESQ-1 inspired patch persistence and the shared tracker/node patch editor.
use leviathan_dsp::patchbay::PatchModule;
use eframe::egui;
use leviathan_dsp::{
    esq1::{
        DcaRegs, EnvRegs, Esq1Patch, Esq1Preset, FilterPanRegs, LfoRegs, LfoWave, ModSrc, OscRegs,
        WaveId, MODE_AM, MODE_CYCLE, MODE_ENV_RESET, MODE_MONO, MODE_OSC_RESET, MODE_SYNC,
    },
    SynthRack,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "OscRegs")]
struct OscDef {
    oct: i8,
    semi: i8,
    fine: u8,
    wave: u8,
    mod_srcs: u8,
    mod1_depth: i8,
    mod2_depth: i8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredOsc(#[serde(with = "OscDef")] OscRegs);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "DcaRegs")]
struct DcaDef {
    level_en: u8,
    mod_srcs: u8,
    mod1_depth: i8,
    mod2_depth: i8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredDca(#[serde(with = "DcaDef")] DcaRegs);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "FilterPanRegs")]
struct FilterDef {
    cutoff: u8,
    reso: u8,
    key_track: u8,
    filt_srcs: u8,
    mod1_depth: i8,
    mod2_depth: i8,
    dca4_env4: u8,
    pan: u8,
    pan_mod_src: u8,
    pan_mod_amt: i8,
    mode_bits: u8,
    glide: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredFilter(#[serde(with = "FilterDef")] FilterPanRegs);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "LfoRegs")]
pub(crate) struct LfoDef {
    freq: u8,
    l1: u8,
    l2: u8,
    delay: u8,
    cfg: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredLfo(#[serde(with = "LfoDef")] LfoRegs);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "EnvRegs")]
pub(crate) struct EnvDef {
    l1: i8,
    l2: i8,
    l3: i8,
    r1: u8,
    r2: u8,
    r3: u8,
    r4: u8,
    lvl_vel: u8,
    atk_vel_kbd: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredEnv(#[serde(with = "EnvDef")] EnvRegs);

/// Named, exact register storage; validation never silently clamps loaded patches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPatch {
    oscs: [StoredOsc; 3],
    dcas: [StoredDca; 3],
    filt: StoredFilter,
    lfos: [StoredLfo; 3],
    envs: [StoredEnv; 4],
}

impl Default for StoredPatch {
    fn default() -> Self {
        Esq1Patch::default().into()
    }
}

impl From<Esq1Patch> for StoredPatch {
    fn from(patch: Esq1Patch) -> Self {
        Self {
            oscs: patch.oscs.map(StoredOsc),
            dcas: patch.dcas.map(StoredDca),
            filt: StoredFilter(patch.filt),
            lfos: patch.lfos.map(StoredLfo),
            envs: patch.envs.map(StoredEnv),
        }
    }
}

impl StoredPatch {
    pub fn patch(self) -> Esq1Patch {
        Esq1Patch {
            oscs: self.oscs.map(|v| v.0),
            dcas: self.dcas.map(|v| v.0),
            filt: self.filt.0,
            lfos: self.lfos.map(|v| v.0),
            envs: self.envs.map(|v| v.0),
        }
    }
}

mod patch_serde {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        patch: &Esq1Patch,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        StoredPatch::from(*patch).serialize(serializer)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Esq1Patch, D::Error> {
        StoredPatch::deserialize(deserializer).map(StoredPatch::patch)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    version: u8,
    #[serde(with = "patch_serde")]
    pub patch: Esq1Patch,
    pub macro_depth: f32,
    pub performance: [f32; 3],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 1,
            patch: Esq1Patch::default(),
            macro_depth: 1.0,
            performance: [0.0; 3],
        }
    }
}

impl Settings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn is_valid(&self) -> bool {
        self.version == 1
            && self.patch.is_valid()
            && self.macro_depth.is_finite()
            && (0.0..=1.0).contains(&self.macro_depth)
            && self
                .performance
                .iter()
                .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
    }
    pub fn apply(self, rack: &mut SynthRack) {
        if self.is_valid() {
            rack.set_esq1(self.patch, self.macro_depth);
            rack.set_esq1_performance(self.performance);
        }
    }
}

#[derive(Default)]
pub struct Esq1Ui {
    open: bool,
    draft: Option<Settings>,
    undo: Vec<Settings>,
    redo: Vec<Settings>,
}

impl Esq1Ui {
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn button(&mut self, ui: &mut egui::Ui, settings: &Settings) {
        if ui.button("ESQ-1 patch editor…").clicked() {
            self.open = true;
            self.draft = Some(*settings);
            self.undo.clear();
            self.redo.clear();
        }
    }
    fn remember(history: &mut Vec<Settings>, settings: Settings) {
        if history.len() == 32 {
            history.remove(0);
        }
        history.push(settings);
    }
    pub fn draw(&mut self, ctx: &egui::Context, settings: &mut Settings) -> bool {
        if !self.open {
            return false;
        }
        let mut open = self.open;
        let mut changed = false;
        egui::Window::new("ESQ-1 · Shared tracker patch")
            .id(egui::Id::new("esq1-patch-editor"))
            .open(&mut open).resizable(true).default_width(720.0)
            .show(ctx, |ui| {
                ui.label("Applies to every ESQ1 tracker lane. Patch Studio nodes keep their own patches.");
                ui.horizontal_wrapped(|ui| {
                    let valid = self.draft.as_ref().is_some_and(Settings::is_valid);
                    if ui.add_enabled(valid, egui::Button::new("Apply patch")).clicked() {
                        if let Some(draft) = self.draft.filter(Settings::is_valid) {
                            if *settings != draft {
                                Self::remember(&mut self.undo, *settings);
                                self.redo.clear();
                                *settings = draft;
                                changed = true;
                            }
                        }
                    }
                    if ui.button("Revert draft").clicked() { self.draft = Some(*settings); }
                    if ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Undo applied")).clicked() {
                        if let Some(previous) = self.undo.pop() {
                            Self::remember(&mut self.redo, *settings);
                            *settings = previous;
                            self.draft = Some(previous);
                            changed = true;
                        }
                    }
                    if ui.add_enabled(!self.redo.is_empty(), egui::Button::new("Redo applied")).clicked() {
                        if let Some(next) = self.redo.pop() {
                            Self::remember(&mut self.undo, *settings);
                            *settings = next;
                            self.draft = Some(next);
                            changed = true;
                        }
                    }
                    if self.draft.as_ref().is_some_and(|draft| *draft != *settings) {
                        ui.label("Unapplied edits");
                    }
                });
                if let Some(draft) = &mut self.draft {
                    ui.add(egui::Slider::new(&mut draft.macro_depth, 0.0..=1.0).text("Tracker macro depth"))
                        .on_hover_text("Zero uses the authored patch. Higher values enable the eight tracker macro offsets.");
                    performance_editor(ui, &mut draft.performance);
                    egui::ScrollArea::vertical()
                        .max_height((ctx.screen_rect().height() * 0.65).max(120.0))
                        .show(ui, |ui| { patch_editor(ui, &mut draft.patch); });
                }
            });
        self.open = open;
        changed
    }
}

/// Saved source values; physical MIDI port selection is separate from this patch editor.
pub fn performance_editor(ui: &mut egui::Ui, performance: &mut [f32; 3]) -> bool {
    let before = *performance;
    ui.collapsing("Performance modulation sources", |ui| {
        ui.small("Saved source levels; named controls can automate these values.");
        for (label, value) in ["Wheel", "Pedal", "Pressure"]
            .into_iter()
            .zip(performance.iter_mut())
        {
            ui.add(egui::Slider::new(value, 0.0..=1.0).text(label));
        }
    });
    before != *performance
}

fn register(ui: &mut egui::Ui, label: &str, value: &mut u8, max: u8) {
    ui.label(label);
    ui.add(egui::DragValue::new(value).range(0..=max).speed(0.2));
}

fn signed_register(ui: &mut egui::Ui, label: &str, value: &mut i8, min: i8, max: i8) {
    ui.label(label);
    ui.add(egui::DragValue::new(value).range(min..=max).speed(0.2));
}

fn source(ui: &mut egui::Ui, id: impl std::hash::Hash, value: &mut u8) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(ModSrc::from_nibble(*value).label())
        .show_ui(ui, |ui| {
            for candidate in ModSrc::ALL {
                ui.selectable_value(value, candidate as u8, candidate.label());
            }
        });
}

fn modulation(ui: &mut egui::Ui, packed: &mut u8, first: &mut i8, second: &mut i8) {
    let mut a = *packed >> 4;
    let mut b = *packed & 15;
    ui.horizontal_wrapped(|ui| {
        ui.label("Mod 1");
        source(ui, "mod-1", &mut a);
        signed_register(ui, "Depth", first, -63, 63);
        ui.label("Mod 2");
        source(ui, "mod-2", &mut b);
        signed_register(ui, "Depth", second, -63, 63);
    });
    *packed = (a << 4) | b;
}

fn mode(ui: &mut egui::Ui, bits: &mut u8, mask: u8, label: &str) {
    let mut enabled = *bits & mask != 0;
    if ui.checkbox(&mut enabled, label).changed() {
        if enabled {
            *bits |= mask;
        } else {
            *bits &= !mask;
        }
    }
}

fn oscillators(ui: &mut egui::Ui, patch: &mut Esq1Patch) {
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("esq1-presets")
            .selected_text("Procedural presets")
            .show_ui(ui, |ui| {
                for preset in Esq1Preset::ALL {
                    if ui.button(preset.label()).clicked() {
                        *patch = preset.patch();
                        ui.close_menu();
                    }
                }
            });
        ui.small("32 procedural waves · ESQ-1 inspired; no original wave ROM");
    });
    for i in 0..3 {
        ui.push_id(("esq-osc", i), |ui| {
            ui.collapsing(format!("Oscillator {} and DCA {}", i + 1, i + 1), |ui| {
                let osc = &mut patch.oscs[i];
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("wave")
                        .selected_text(WaveId::from_u8(osc.wave).label())
                        .show_ui(ui, |ui| {
                            for wave in WaveId::ALL {
                                ui.selectable_value(&mut osc.wave, wave as u8, wave.label());
                            }
                        });
                    signed_register(ui, "Octave", &mut osc.oct, -3, 3);
                    signed_register(ui, "Semitone", &mut osc.semi, 0, 11);
                    register(ui, "Fine", &mut osc.fine, 31);
                });
                ui.push_id("osc-mod", |ui| {
                    modulation(
                        ui,
                        &mut osc.mod_srcs,
                        &mut osc.mod1_depth,
                        &mut osc.mod2_depth,
                    )
                });
                let dca = &mut patch.dcas[i];
                ui.horizontal_wrapped(|ui| {
                    let mut enabled = dca.enabled();
                    let mut level = dca.level();
                    ui.checkbox(&mut enabled, "DCA enabled");
                    register(ui, "Level", &mut level, 63);
                    dca.level_en = (if enabled { 0x80 } else { 0 }) | level;
                });
                ui.push_id("dca-mod", |ui| {
                    modulation(
                        ui,
                        &mut dca.mod_srcs,
                        &mut dca.mod1_depth,
                        &mut dca.mod2_depth,
                    )
                });
            });
        });
    }
}

fn levels(ui: &mut egui::Ui, e: &mut EnvRegs) {
    ui.horizontal_wrapped(|ui| {
        signed_register(ui, "Level 1", &mut e.l1, -63, 63);
        signed_register(ui, "Level 2", &mut e.l2, -63, 63);
        signed_register(ui, "Level 3", &mut e.l3, -63, 63);
        ui.label("Level 4 = 0");
    });
    ui.horizontal_wrapped(|ui| {
        register(ui, "Rate 1", &mut e.r1, 63);
        register(ui, "Rate 2", &mut e.r2, 63);
        register(ui, "Rate 3", &mut e.r3, 63);
        register(ui, "Release", &mut e.r4, 63);
    });
    ui.horizontal_wrapped(|ui| {
        register(ui, "Velocity → level", &mut e.lvl_vel, 63);
        let mut velocity = e.atk_vel_kbd >> 4;
        let mut keyboard = e.atk_vel_kbd & 15;
        register(ui, "Velocity → attack", &mut velocity, 15);
        register(ui, "Key → decay", &mut keyboard, 15);
        e.atk_vel_kbd = (velocity << 4) | keyboard;
    });
}

fn lfo_controls(ui: &mut egui::Ui, lfo: &mut LfoRegs, standalone: bool) {
    ui.horizontal_wrapped(|ui| {
        register(ui, "Frequency", &mut lfo.freq, 63);
        register(ui, "Start depth", &mut lfo.l1, 63);
        register(ui, "End depth", &mut lfo.l2, 63);
        register(ui, "Delay", &mut lfo.delay, 63);
    });
    ui.horizontal_wrapped(|ui| {
        let mut wave = LfoWave::from_bits(lfo.cfg >> 6);
        egui::ComboBox::from_id_salt("wave")
            .selected_text(wave.label())
            .show_ui(ui, |ui| {
                for candidate in LfoWave::ALL {
                    ui.selectable_value(&mut wave, candidate, candidate.label());
                }
            });
        let mut reset = lfo.cfg & 0x20 != 0;
        let mut humanize = lfo.cfg & 0x10 != 0;
        let mut mod_source = lfo.cfg & 15;
        ui.checkbox(&mut reset, "Reset on note");
        ui.checkbox(&mut humanize, "Humanize");
        if !standalone {
            source(ui, "lfo-source", &mut mod_source);
        }
        lfo.cfg = (wave as u8) << 6
            | (u8::from(reset) << 5)
            | (u8::from(humanize) << 4)
            | mod_source;
    });
}

/// Complete register editor shared by the tracker window and node inspector.
pub fn patch_editor(ui: &mut egui::Ui, patch: &mut Esq1Patch) -> bool {
    let before = *patch;
    oscillators(ui, patch);
    ui.collapsing("Filter, DCA4 and stereo pan", |ui| {
        let f = &mut patch.filt;
        ui.horizontal_wrapped(|ui| {
            register(ui, "Cutoff", &mut f.cutoff, 127);
            register(ui, "Resonance", &mut f.reso, 31);
            register(ui, "Key tracking", &mut f.key_track, 63);
            register(ui, "ENV4 → DCA4", &mut f.dca4_env4, 63);
        });
        ui.push_id("filter-mod", |ui| {
            modulation(ui, &mut f.filt_srcs, &mut f.mod1_depth, &mut f.mod2_depth)
        });
        ui.horizontal_wrapped(|ui| {
            register(ui, "Pan · 8 = center", &mut f.pan, 15);
            ui.label("Pan modulation");
            source(ui, "pan-source", &mut f.pan_mod_src);
            signed_register(ui, "Depth", &mut f.pan_mod_amt, -63, 63);
            register(ui, "Glide", &mut f.glide, 63);
        });
        ui.horizontal_wrapped(|ui| {
            mode(ui, &mut f.mode_bits, MODE_SYNC, "Sync");
            mode(ui, &mut f.mode_bits, MODE_AM, "AM");
            mode(ui, &mut f.mode_bits, MODE_MONO, "Mono");
            mode(ui, &mut f.mode_bits, MODE_ENV_RESET, "Reset envelopes");
            mode(ui, &mut f.mode_bits, MODE_OSC_RESET, "Reset oscillators");
            mode(ui, &mut f.mode_bits, MODE_CYCLE, "Finish ENV4 after gate off");
        });
    });
    for i in 0..4 {
        ui.push_id(("esq-env", i), |ui| {
            ui.collapsing(format!("Envelope {}", i + 1), |ui| {
                levels(ui, &mut patch.envs[i]);
            });
        });
    }
    for i in 0..3 {
        ui.push_id(("esq-lfo", i), |ui| {
            ui.collapsing(format!("LFO {}", i + 1), |ui| {
                lfo_controls(ui, &mut patch.lfos[i], false);
            });
        });
    }
    *patch != before
}

pub fn components() -> [PatchModule; 5] {
    [
        PatchModule::Esq1Osc {
            patch: Esq1Patch::default(),
            sources: [ModSrc::Env1 as u8, ModSrc::Lfo1 as u8],
        },
        PatchModule::Esq1Filter { cutoff_hz: 2200.0, resonance: 0.2 },
        PatchModule::Esq1Envelope { env: Esq1Patch::default().envs[3], reset: true },
        PatchModule::Esq1Lfo {
            regs: LfoRegs::new(40, 63, 63, 0, LfoWave::Triangle, true, false, ModSrc::Off),
        },
        PatchModule::Esq1Dca { level: 1.0, pan: 0.0 },
    ]
}

pub fn component_editor(ui: &mut egui::Ui, module: &mut PatchModule) -> bool {
    let before = *module;
    match module {
        PatchModule::Esq1Osc { patch, sources } => {
            ui.small("Free-running at C4. Reset restarts all three. Mix includes DCA and AM. OSC outputs are raw.");
            oscillators(ui, patch);
            mode(ui, &mut patch.filt.mode_bits, MODE_SYNC, "Sync OSC2 to OSC1");
            mode(ui, &mut patch.filt.mode_bits, MODE_AM, "AM OSC1 × OSC2");
            ui.small("Assign each ±10 V jack to a modulation source. Unassigned sources are silent.");
            ui.horizontal_wrapped(|ui| {
                ui.label("Mod A");
                source(ui, "mod-a", &mut sources[0]);
                ui.label("Mod B");
                source(ui, "mod-b", &mut sources[1]);
            });
        }
        PatchModule::Esq1Filter { cutoff_hz, resonance } => {
            ui.small("Independent four-pole low-pass per side. Resonance CV adds 0.1/V.");
            ui.add(egui::Slider::new(cutoff_hz, 20.0..=20_000.0).logarithmic(true).text("Cutoff Hz"));
            ui.add(egui::Slider::new(resonance, 0.0..=1.0).text("Resonance"));
        }
        PatchModule::Esq1Envelope { env, reset } => {
            ui.small("Signed ±10 V output. Velocity defaults to 10 V. Key tracks decay at 1 V/oct.");
            ui.checkbox(reset, "Restart from zero");
            levels(ui, env);
        }
        PatchModule::Esq1Lfo { regs } => {
            ui.small("±5 V output. Trigger restarts the depth ramp. Depth CV adds up to full depth at 10 V.");
            lfo_controls(ui, regs, true);
        }
        PatchModule::Esq1Dca { level, pan } => {
            ui.small("Envelope defaults to 10 V. Pan CV spans ±5 V. Equal-power centre attenuates each side by 3 dB.");
            ui.add(egui::Slider::new(level, 0.0..=1.0).text("Level"));
            ui.add(egui::Slider::new(pan, -1.0..=1.0).text("Pan"));
        }
        _ => return false,
    }
    *module != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_round_trip_named_registers_without_changing_a_byte() {
        for preset in Esq1Preset::ALL {
            let expected = preset.patch();
            let wire = serde_json::to_string(&StoredPatch::from(expected)).unwrap();
            assert!(wire.contains("mod1_depth") && wire.contains("atk_vel_kbd"));
            let actual: StoredPatch = serde_json::from_str(&wire).unwrap();
            assert_eq!(actual.patch(), expected);
            assert!(actual.patch().is_valid(), "{}", preset.label());
        }
    }

    #[test]
    fn settings_default_and_invalid_registers_are_distinct() {
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(settings.is_default() && settings.is_valid());
        let mut value = serde_json::to_value(settings).unwrap();
        value["patch"]["oscs"][0]["wave"] = 32.into();
        let invalid: Settings = serde_json::from_value(value).unwrap();
        assert!(!invalid.is_valid());
        let mut invalid = settings;
        invalid.macro_depth = f32::NAN;
        assert!(!invalid.is_valid());
        invalid.macro_depth = 1.01;
        assert!(!invalid.is_valid());
        invalid = settings;
        invalid.patch.filt.pan = 16;
        assert!(!invalid.is_valid());
    }
}
