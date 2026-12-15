use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::dynamics::{CompressorParams, HighPassParams, StereoParams};
use leviathan_dsp::lane_dynamics::LaneDynamics;
use leviathan_dsp::{LaneChannel, ALL_LANES_AUDIBLE, DEFAULT_LANE_CHANNELS};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(remote = "LaneChannel")]
struct LaneChannelDef {
    level: f32,
    pan: f32,
    delay_send: f32,
    #[serde(default)]
    fx_send: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StoredLaneChannel(#[serde(with = "LaneChannelDef")] pub LaneChannel);

fn default_channels() -> [StoredLaneChannel; NUM_LANES] {
    DEFAULT_LANE_CHANNELS.map(StoredLaneChannel)
}

fn deserialize_channels<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<[StoredLaneChannel; NUM_LANES], D::Error> {
    leviathan_core::lane_serde::deserialize_with_defaults(
        deserializer,
        |lane| StoredLaneChannel(DEFAULT_LANE_CHANNELS[lane]),
    )
}

fn enabled() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "CompressorParams", default = "CompressorParams::default", deny_unknown_fields)]
struct CompressorDef {
    #[serde(default = "enabled")]
    enabled: bool,
    threshold_dbfs: f32,
    ratio: f32,
    knee_db: f32,
    attack_ms: f32,
    release_ms: f32,
    sidechain_hpf_hz: f32,
    makeup_db: f32,
    mix: f32,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "StereoParams", default = "StereoParams::default", deny_unknown_fields)]
struct WidthDef {
    #[serde(default = "enabled")]
    enabled: bool,
    width_pct: f32,
    bass_mono: bool,
    crossover_hz: f32,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "HighPassParams", default = "HighPassParams::default", deny_unknown_fields)]
struct HighPassDef {
    #[serde(default = "enabled")]
    enabled: bool,
    frequency_hz: f32,
    slope_db_per_octave: u8,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LaneDynamicsDef {
    #[serde(with = "HighPassDef")]
    high_pass: HighPassParams,
    #[serde(with = "CompressorDef")]
    compressor: CompressorParams,
    #[serde(with = "WidthDef")]
    width: StereoParams,
    sidechain_from_lane: Option<u8>,
    #[serde(
        rename = "sidechain_lane",
        skip_serializing,
        deserialize_with = "reject_legacy_sidechain_lane"
    )]
    _legacy_sidechain_lane: (),
}

fn reject_legacy_sidechain_lane<'de, D: serde::Deserializer<'de>>(_: D) -> Result<(), D::Error> {
    Err(serde::de::Error::custom(
        "`sidechain_lane` is obsolete. Use zero-based `sidechain_from_lane`",
    ))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "LaneDynamicsDef", into = "LaneDynamicsDef")]
pub struct StoredLaneDynamics(pub LaneDynamics);

impl From<LaneDynamicsDef> for StoredLaneDynamics {
    fn from(settings: LaneDynamicsDef) -> Self {
        Self(LaneDynamics {
            high_pass: settings.high_pass,
            compressor: settings.compressor,
            width: settings.width,
            sidechain_from_lane: settings.sidechain_from_lane,
        })
    }
}

impl From<StoredLaneDynamics> for LaneDynamicsDef {
    fn from(StoredLaneDynamics(settings): StoredLaneDynamics) -> Self {
        Self {
            high_pass: settings.high_pass,
            compressor: settings.compressor,
            width: settings.width,
            sidechain_from_lane: settings.sidechain_from_lane,
            _legacy_sidechain_lane: (),
        }
    }
}

fn dynamics_are_default(settings: &[StoredLaneDynamics; NUM_LANES]) -> bool {
    *settings == [StoredLaneDynamics::default(); NUM_LANES]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaneMix {
    // Keep Project snapshots small. The audio worker receives fixed-size DSP settings only.
    #[serde(default, skip_serializing_if = "crate::mix_buses::MixBuses::is_default")]
    pub mix_buses: Box<crate::mix_buses::MixBuses>,
    #[serde(default)]
    pub mute_mask: u8,
    #[serde(default)]
    pub solo_mask: u8,
    #[serde(default = "default_channels", deserialize_with = "deserialize_channels")]
    pub channels: [StoredLaneChannel; NUM_LANES],
    #[serde(
        default,
        deserialize_with = "leviathan_core::lane_serde::deserialize",
        skip_serializing_if = "dynamics_are_default"
    )]
    pub lane_dynamics: [StoredLaneDynamics; NUM_LANES],
}

impl Default for LaneMix {
    fn default() -> Self {
        Self {
            mix_buses: Default::default(),
            mute_mask: 0,
            solo_mask: 0,
            channels: default_channels(),
            lane_dynamics: Default::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneMixAction {
    Mute(usize),
    Solo(usize),
    Clear,
}

impl LaneMix {
    pub fn dsp_channels(&self) -> [LaneChannel; NUM_LANES] {
        self.channels.map(|channel| channel.0)
    }

    pub fn audible_mask(&self) -> u8 {
        let solo = self.solo_mask;
        let selected = if solo == 0 { ALL_LANES_AUDIBLE } else { solo };
        selected & !self.mute_mask
    }

    pub fn is_valid(&self) -> bool {
        self.mix_buses.settings().valid() && self.channels.iter().all(|channel| channel.0.is_valid())
    }

    pub fn apply(&mut self, action: LaneMixAction) {
        match action {
            LaneMixAction::Mute(lane) => self.mute_mask ^= 1 << lane,
            LaneMixAction::Solo(lane) => self.solo_mask ^= 1 << lane,
            LaneMixAction::Clear => {
                self.mute_mask = 0;
                self.solo_mask = 0;
            }
        }
    }

    pub fn header(&mut self, ui: &mut egui::Ui, name: &str, lane: usize) {
        let bit = 1 << lane;
        let accent = crate::ui_style::lane_color(lane);
        let muted = self.mute_mask & bit != 0;
        let soloed = self.solo_mask & bit != 0;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let bar_w = (ui.available_width() - 4.0).max(24.0);
            let (bar, _) = ui.allocate_exact_size(egui::vec2(bar_w, 2.5), egui::Sense::hover());
            ui.painter().rect_filled(
                bar,
                1.0,
                if muted { crate::ui_style::TEXT_DIM } else { accent },
            );
            ui.label(
                egui::RichText::new(name)
                    .monospace()
                    .strong()
                    .color(if muted {
                        crate::ui_style::TEXT_DIM
                    } else {
                        crate::ui_style::TEXT_PRIMARY
                    }),
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if crate::audio_widgets::pad_toggle(
                    ui,
                    "M",
                    muted,
                    crate::ui_style::ACCENT_AMBER_BG,
                    crate::ui_style::ACCENT_AMBER,
                )
                .on_hover_text(format!("Mute lane (Alt+{})", lane + 1))
                .clicked()
                {
                    self.apply(LaneMixAction::Mute(lane));
                }
                if crate::audio_widgets::pad_toggle(
                    ui,
                    "S",
                    soloed,
                    crate::ui_style::ACCENT_EMERALD_BG,
                    crate::ui_style::ACCENT_EMERALD,
                )
                .on_hover_text(format!("Solo lane (Alt+Shift+{})", lane + 1))
                .clicked()
                {
                    self.apply(LaneMixAction::Solo(lane));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_stage_is_enabled_by_its_object_unless_explicitly_disabled() {
        let deserialize = |json| serde_json::from_str::<StoredLaneDynamics>(json).unwrap().0;
        let active = deserialize(r#"{"high_pass": {}, "compressor": {}, "width": {}}"#);
        assert!(active.high_pass.enabled && active.compressor.enabled && active.width.enabled);
        let disabled = deserialize(r#"{
            "high_pass": {"enabled": false},
            "compressor": {"enabled": false},
            "width": {"enabled": false}
        }"#);
        assert_eq!(disabled, LaneDynamics::default());
        assert_eq!(deserialize("{}"), LaneDynamics::default());
    }

    #[test]
    fn mute_excludes_a_lane_even_when_soloed() {
        let mut mix = LaneMix::default();
        assert_eq!(mix.audible_mask(), 0xff);
        mix.apply(LaneMixAction::Mute(6));
        assert_eq!(mix.audible_mask(), 0xbf);
        mix.apply(LaneMixAction::Solo(6));
        assert_eq!(mix.audible_mask(), 0);
        mix.apply(LaneMixAction::Solo(7));
        assert_eq!(mix.audible_mask(), 0x80);
        mix.channels[0].0.pan = -1.0;
        mix.apply(LaneMixAction::Clear);
        assert_eq!(mix.audible_mask(), 0xff);
        assert_eq!(mix.channels[0].0.pan, -1.0);
    }
}
