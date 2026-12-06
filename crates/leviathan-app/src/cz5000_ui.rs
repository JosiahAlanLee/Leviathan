//! CZ-5000 performance and BBD-inspired chorus persistence/editor helpers.
use eframe::egui;
use leviathan_dsp::mn3209_chorus::{ChorusMode, ChorusPreset, Mn3209Params};
use leviathan_dsp::{
    cz5000::{Cz5000PerfRegs, Cz5000PlayMode},
    cz_lane,
};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Cz5000PlayMode", rename_all = "snake_case")]
enum PlayModeDef {
    Poly8Normal,
    ToneMix4Stack,
    KeySplit,
    Multi8Polyrhythm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "ChorusMode", rename_all = "snake_case")]
enum ChorusModeDef {
    CzQuadrature,
    DualEnsemble,
    DimensionSpatial,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Mn3209Params", default)]
struct ChorusDef {
    #[serde(with = "ChorusModeDef")]
    mode: ChorusMode,
    depth: f32,
    rate_hz: f32,
    mix: f32,
    bbd_cutoff_hz: f32,
    drive: f32,
    noise_level: f32,
    stereo_width: f32,
}

impl Default for ChorusDef {
    fn default() -> Self {
        let params = Mn3209Params::default();
        Self {
            mode: params.mode,
            depth: params.depth,
            rate_hz: params.rate_hz,
            mix: params.mix,
            bbd_cutoff_hz: params.bbd_cutoff_hz,
            drive: params.drive,
            noise_level: params.noise_level,
            stereo_width: params.stereo_width,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StoredChorus(#[serde(with = "ChorusDef")] pub Mn3209Params);

impl Default for StoredChorus {
    fn default() -> Self {
        Self(Mn3209Params::default())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Cz5000PerfRegs", default)]
struct PerformanceDef {
    #[serde(with = "PlayModeDef")]
    mode: Cz5000PlayMode,
    split_note: u8,
    chip_a_octave: i8,
    chip_b_octave: i8,
    tone_a_level: f32,
    tone_b_level: f32,
    tone_b_detune_cents: f32,
    chip_pan_spread: f32,
    vel_to_dcw: f32,
    vel_to_dca: f32,
    track_loop_lens: [u8; 8],
    track_transpose: [i8; 8],
    track_enabled: u8,
    bytebus_dcw_depth: f32,
    bytebus_reset_dividers: bool,
    #[serde(with = "ChorusDef")]
    chorus: Mn3209Params,
}

impl Default for PerformanceDef {
    fn default() -> Self {
        let perf = Cz5000PerfRegs::default();
        Self {
            mode: perf.mode,
            split_note: perf.split_note,
            chip_a_octave: perf.chip_a_octave,
            chip_b_octave: perf.chip_b_octave,
            tone_a_level: perf.tone_a_level,
            tone_b_level: perf.tone_b_level,
            tone_b_detune_cents: perf.tone_b_detune_cents,
            chip_pan_spread: perf.chip_pan_spread,
            vel_to_dcw: perf.vel_to_dcw,
            vel_to_dca: perf.vel_to_dca,
            track_loop_lens: perf.track_loop_lens,
            track_transpose: perf.track_transpose,
            track_enabled: perf.track_enabled,
            bytebus_dcw_depth: perf.bytebus_dcw_depth,
            bytebus_reset_dividers: perf.bytebus_reset_dividers,
            chorus: perf.chorus,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StoredPerformance(#[serde(with = "PerformanceDef")] pub Cz5000PerfRegs);

impl Default for StoredPerformance {
    fn default() -> Self {
        Self(Cz5000PerfRegs::default())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredLane {
    pub enabled: bool,
    pub tone_mix: bool,
    pub macro_depth: f32,
    pub tone_b: Option<crate::cz_ui::StoredTone>,
    pub tone_b_detune_cents: f32,
    pub tone_b_mix: f32,
    pub chorus: StoredChorus,
}

impl Default for StoredLane {
    fn default() -> Self {
        Self {
            enabled: false,
            tone_mix: false,
            macro_depth: 1.0,
            tone_b: None,
            tone_b_detune_cents: 0.0,
            tone_b_mix: 0.5,
            chorus: StoredChorus::default(),
        }
    }
}

impl StoredLane {
    pub fn runtime(self) -> cz_lane::Config {
        cz_lane::Config {
            enabled: self.enabled,
            tone_mix: self.tone_mix,
            macro_depth: self.macro_depth,
            tone_b: self.tone_b.map(crate::cz_ui::StoredTone::tone),
            tone_b_detune_cents: self.tone_b_detune_cents,
            tone_b_mix: self.tone_b_mix,
            chorus: self.chorus.0,
        }
    }
    pub fn is_valid(&self) -> bool {
        self.tone_b
            .as_ref()
            .is_none_or(|tone| crate::cz_ui::valid(&tone.tone()))
            && self.macro_depth.is_finite()
            && (0.0..=1.0).contains(&self.macro_depth)
            && self.tone_b_detune_cents.is_finite()
            && (-50.0..=50.0).contains(&self.tone_b_detune_cents)
            && self.tone_b_mix.is_finite()
            && (0.0..=1.0).contains(&self.tone_b_mix)
            && self.chorus.0.is_valid()
    }
}

/// Heap-owned DSP storage, initialized in place before entering real time.
/// The RefCell stays small; the large State is never moved through a thread stack.
pub struct CzLaneHost {
    state: RefCell<Box<cz_lane::State>>,
}

impl CzLaneHost {
    pub fn borrow_mut(&self) -> std::cell::RefMut<'_, cz_lane::State> {
        std::cell::RefMut::map(self.state.borrow_mut(), |state| &mut **state)
    }
}

impl cz_lane::Host for CzLaneHost {
    fn borrow_mut(&self) -> std::cell::RefMut<'_, cz_lane::State> {
        self.borrow_mut()
    }

    fn borrow(&self) -> std::cell::Ref<'_, cz_lane::State> {
        std::cell::Ref::map(self.state.borrow(), |state| &**state)
    }
}

pub fn new_lane_state(rate: f32) -> CzLaneHost {
    CzLaneHost {
        state: RefCell::new(crate::init_box(|slot| cz_lane::State::init(slot, rate))),
    }
}

pub fn tone_editor(ui: &mut egui::Ui, tone: &mut leviathan_dsp::cz_env::CzTonePatch) -> bool {
    use leviathan_dsp::cz_env::{CzPreset, CzTonePatch};
    let before = *tone;
    egui::ComboBox::from_id_salt("cz-full-tone-presets")
        .selected_text("Authored tone presets")
        .show_ui(ui, |ui| {
            for (name, preset) in [
                ("Brass ensemble", CzPreset::BrassEnsemble),
                ("Resonance bell", CzPreset::ResoSweepBell),
                ("Electric piano", CzPreset::ElectricPiano8Stage),
                ("Bass pluck", CzPreset::SplitBassPluck),
                ("Step sequence", CzPreset::StepArpWaveSeq),
                ("Noise chime", CzPreset::CosmicNoiseChime),
            ] {
                if ui.button(name).clicked() {
                    *tone = CzTonePatch::preset(preset);
                    ui.close_menu();
                }
            }
        });
    crate::cz_ui::tone_editor(ui, tone);
    *tone != before
}

pub fn lane_editor(ui: &mut egui::Ui, lane: &mut StoredLane) -> bool {
    let before = *lane;
    ui.checkbox(&mut lane.enabled, "Enable CZ-5000 layer / chorus");
    ui.small("This optional layer and chorus apply only to CZPD notes on this lane. Tone A keeps its selected CZ engine; Tone Mix can blend step controls into explicit A/B programs without replacing their eight-stage envelopes.");
    ui.checkbox(&mut lane.tone_mix, "Tone Mix: add Tone B");
    ui.small("Changing Enable, Tone Mix, or the Tone B program restarts this lane’s held CZ note. Live macro-depth changes preserve the note.");
    ui.add(egui::Slider::new(&mut lane.macro_depth, 0.0..=1.0).text("A/B macro depth"));
    ui.add(egui::Slider::new(&mut lane.tone_b_mix, 0.0..=1.0).text("Tone B mix"));
    ui.add(
        egui::Slider::new(&mut lane.tone_b_detune_cents, -50.0..=50.0)
            .suffix(" cents")
            .text("Tone B detune"),
    );
    ui.horizontal_wrapped(|ui| {
        if ui.button("Tone B follows macros").clicked() {
            lane.tone_b = None;
        }
        if ui.button("Edit full Tone B").clicked() {
            lane.tone_b.get_or_insert_with(Default::default);
        }
    });
    if let Some(stored) = &mut lane.tone_b {
        ui.small("A/B macro depth 0 retains authored explicit tones. Depth 1 applies the full deviation from neutral step macros; neutral macro values leave the programs unchanged. Macro-backed voices keep their normal controls.");
        ui.collapsing("Tone B · complete eight-stage envelopes", |ui| {
            let mut tone = stored.tone();
            tone_editor(ui, &mut tone);
            *stored = tone.into();
        });
    } else {
        ui.small("Tone B uses the native macro voice and current CZ step locks. Explicit Tone B keeps its full envelope program and can blend in step controls with macro depth.");
    }
    ui.collapsing("MN3209-inspired chorus", |ui| {
        chorus_editor(ui, &mut lane.chorus.0);
    });
    *lane != before
}

pub fn performance_editor(ui: &mut egui::Ui, perf: &mut Cz5000PerfRegs) -> bool {
    let before = *perf;
    egui::ComboBox::from_id_salt("cz5000-mode")
        .selected_text(perf.mode.label())
        .show_ui(ui, |ui| {
            for mode in Cz5000PlayMode::ALL {
                ui.selectable_value(&mut perf.mode, mode, mode.label());
            }
        });
    ui.small("Changing mode clears this node’s voices, chorus and divider phases, then restarts a held gate.");
    ui.horizontal_wrapped(|ui| {
        ui.label("Split note");
        ui.add(egui::DragValue::new(&mut perf.split_note).range(24..=96));
        ui.label("A octave");
        ui.add(egui::DragValue::new(&mut perf.chip_a_octave).range(-2..=2));
        ui.label("B octave");
        ui.add(egui::DragValue::new(&mut perf.chip_b_octave).range(-2..=2));
    });
    ui.add(egui::Slider::new(&mut perf.tone_a_level, 0.0..=1.0).text("Tone A level"));
    ui.add(egui::Slider::new(&mut perf.tone_b_level, 0.0..=1.0).text("Tone B level"));
    ui.add(
        egui::Slider::new(&mut perf.tone_b_detune_cents, -50.0..=50.0)
            .suffix(" cents")
            .text("Tone B detune"),
    );
    ui.add(egui::Slider::new(&mut perf.chip_pan_spread, 0.0..=1.0).text("A/B stereo spread"));
    ui.small("Spread 0 centers both chips; increasing spread places A left and B right. Poly mode uses Tone A on both chips.");
    ui.add(egui::Slider::new(&mut perf.vel_to_dcw, 0.0..=1.0).text("Velocity → DCW"));
    ui.add(egui::Slider::new(&mut perf.vel_to_dca, 0.0..=1.0).text("Velocity → DCA"));
    ui.add(egui::Slider::new(&mut perf.bytebus_dcw_depth, 0.0..=1.0).text("ByteBus → DCW"));
    ui.checkbox(
        &mut perf.bytebus_reset_dividers,
        "ByteBus B7 rising edge resets Multi dividers",
    );
    ui.collapsing("Multi · eight pulse-divided slots", |ui| {
        ui.small("Incoming gate attacks advance each slot’s divider; disabled slots remain silent. An enabled slot triggers when its counter is zero. These are divided triggers with authored transposition, not stored note phrases.");
        egui::Grid::new("cz5000-slots").striped(true).show(ui, |ui| {
            ui.label("Slot"); ui.label("Enabled"); ui.label("Every N attacks"); ui.label("Transpose"); ui.end_row();
            for slot in 0..8 {
                ui.label(format!("{}{}", if slot < 4 { "A" } else { "B" }, slot % 4 + 1));
                let mut enabled = perf.track_enabled & (1 << slot) != 0;
                if ui.checkbox(&mut enabled, "").changed() {
                    if enabled { perf.track_enabled |= 1 << slot; } else { perf.track_enabled &= !(1 << slot); }
                }
                ui.add(egui::DragValue::new(&mut perf.track_loop_lens[slot]).range(1..=16));
                ui.add(egui::DragValue::new(&mut perf.track_transpose[slot]).range(-24..=24).suffix(" st"));
                ui.end_row();
            }
        });
    });
    ui.collapsing("MN3209-inspired chorus", |ui| {
        chorus_editor(ui, &mut perf.chorus);
    });
    *perf != before
}

/// The explicit palette choice enables a chorus; omitted saved settings stay dry.
pub fn audible_chorus() -> Mn3209Params {
    ChorusPreset::CzSliderHalf.params()
}

pub fn chorus_editor(ui: &mut egui::Ui, params: &mut Mn3209Params) -> bool {
    let before = *params;
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("bbd-presets")
            .selected_text("Chorus presets")
            .show_ui(ui, |ui| {
                for preset in ChorusPreset::ALL {
                    if ui.button(preset.label()).clicked() {
                        *params = preset.params();
                        ui.close_menu();
                    }
                }
            });
        egui::ComboBox::from_id_salt("bbd-mode")
            .selected_text(params.mode.label())
            .show_ui(ui, |ui| {
                for mode in ChorusMode::ALL {
                    ui.selectable_value(&mut params.mode, mode, mode.label());
                }
            });
        if ui.button("Dry / off").clicked() {
            params.depth = 0.0;
        }
    });
    ui.add(egui::Slider::new(&mut params.depth, 0.0..=1.0).text("Chorus depth"));
    ui.add(egui::Slider::new(&mut params.mix, 0.0..=1.0).text("Wet mix"));
    ui.add(
        egui::Slider::new(&mut params.rate_hz, 0.08..=6.0)
            .logarithmic(true)
            .suffix(" Hz")
            .text("Sweep rate"),
    );
    ui.add(
        egui::Slider::new(&mut params.bbd_cutoff_hz, 2_500.0..=12_000.0)
            .logarithmic(true)
            .suffix(" Hz")
            .text("BBD low-pass"),
    );
    ui.add(egui::Slider::new(&mut params.drive, 0.0..=1.0).text("BBD drive"));
    ui.add(
        egui::Slider::new(&mut params.noise_level, 0.0..=0.005)
            .fixed_decimals(5)
            .text("Noise floor"),
    );
    ui.add(egui::Slider::new(&mut params.stereo_width, 0.0..=1.0).text("Wet stereo width"));
    ui.small("Depth 0 or wet mix 0 is exact dry bypass. The dry signal preserves left/right; wet width 0 averages the wet channels to mono, width 1 keeps them separate.");
    ui.small("Authored fractional-delay BBD-inspired chorus; clocked-bucket and hardware parity have not been established. Noise is optional.");
    *params != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omitted_performance_and_chorus_fields_use_the_dsp_defaults() {
        let perf: StoredPerformance = serde_json::from_str("{}").unwrap();
        assert_eq!(perf, StoredPerformance::default());
        let chorus: StoredChorus = serde_json::from_str("{}").unwrap();
        assert_eq!(chorus, StoredChorus::default());
        let partial: StoredPerformance =
            serde_json::from_str(r#"{"tone_b_detune_cents":7.5}"#).unwrap();
        assert_eq!(
            partial.0,
            Cz5000PerfRegs {
                tone_b_detune_cents: 7.5,
                ..Default::default()
            }
        );
    }

    #[test]
    fn chorus_presets_round_trip_without_silently_normalizing_invalid_values() {
        for preset in ChorusPreset::ALL {
            let stored = StoredChorus(preset.params());
            let encoded = serde_json::to_vec(&stored).unwrap();
            let restored: StoredChorus = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(restored, stored);
            assert!(restored.0.is_valid());
        }
        let mut invalid = StoredChorus::default();
        invalid.0.mix = 1.5;
        let restored: StoredChorus =
            serde_json::from_slice(&serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert_eq!(restored.0.mix, 1.5);
        assert!(!restored.0.is_valid());
        assert_eq!(StoredChorus::default().0.depth, 0.0);
        assert_eq!(StoredChorus::default().0.noise_level, 0.0);
    }
}
