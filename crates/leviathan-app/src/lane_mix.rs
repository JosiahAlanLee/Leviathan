use eframe::egui;
use leviathan_core::NUM_LANES;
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

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaneMix {
    #[serde(default)]
    pub mute_mask: u8,
    #[serde(default)]
    pub solo_mask: u8,
    #[serde(default = "default_channels", deserialize_with = "deserialize_channels")]
    pub channels: [StoredLaneChannel; NUM_LANES],
}

impl Default for LaneMix {
    fn default() -> Self {
        Self {
            mute_mask: 0,
            solo_mask: 0,
            channels: default_channels(),
        }
    }
}

#[derive(Clone, Copy)]
pub enum LaneMixAction {
    Mute(usize),
    Solo(usize),
    Clear,
}

impl LaneMix {
    pub fn dsp_channels(self) -> [LaneChannel; NUM_LANES] {
        self.channels.map(|channel| channel.0)
    }

    pub fn audible_mask(self) -> u8 {
        let solo = self.solo_mask;
        let selected = if solo == 0 { ALL_LANES_AUDIBLE } else { solo };
        selected & !self.mute_mask
    }

    pub fn is_valid(self) -> bool {
        self.channels.iter().all(|channel| channel.0.is_valid())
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
