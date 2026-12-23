//! Learnable, project-persistent performance CC mappings. Dispatch stays on
//! the UI thread and uses the existing performance/AudioCommand paths.
use eframe::egui;
use leviathan_core::morph::MAX_MORPH_SNAPSHOTS;
use serde::{Deserialize, Serialize};

use crate::performance::Action;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    #[default]
    Morph,
    SnapshotA,
    SnapshotB,
}

impl Target {
    pub const ALL: [Self; 3] = [Self::Morph, Self::SnapshotA, Self::SnapshotB];

    pub fn label(self) -> &'static str {
        match self {
            Self::Morph => "Morph value",
            Self::SnapshotA => "Snapshot A",
            Self::SnapshotB => "Snapshot B",
        }
    }

    fn order(self) -> usize {
        Self::ALL.iter().position(|target| *target == self).unwrap_or(0)
    }

    fn action(self, value: u8) -> Action {
        match self {
            Self::Morph => Action::Morph(f32::from(value) / 127.0_f32),
            Self::SnapshotA | Self::SnapshotB => {
                let index = (u16::from(value) * MAX_MORPH_SNAPSHOTS as u16 / 128) as u8;
                if self == Self::SnapshotA {
                    Action::SnapshotA(index)
                } else {
                    Action::SnapshotB(index)
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub channel: u8,
    pub controller: u8,
    pub target: Target,
}

pub fn action(mappings: &[Mapping], channel: u8, controller: u8, value: u8) -> Option<Action> {
    mappings
        .iter()
        .find(|mapping| mapping.channel == channel && mapping.controller == controller)
        .map(|mapping| mapping.target.action(value))
}

pub fn valid(mappings: &[Mapping]) -> bool {
    mappings.len() <= Target::ALL.len()
        && mappings.iter().all(|mapping| {
            mapping.channel <= 15 && mapping.controller <= 127
        })
        && mappings.iter().enumerate().all(|(index, mapping)| {
            !mappings[..index].iter().any(|previous| {
                previous.target == mapping.target
                    || (previous.channel == mapping.channel
                        && previous.controller == mapping.controller)
            })
        })
}

#[derive(Default)]
pub struct Learn {
    selected: Target,
    armed: Option<Target>,
    pending: Option<Mapping>,
}

impl Learn {
    /// Capture instead of performing the CC while learn mode is armed.
    pub fn capture(&mut self, channel: u8, controller: u8) -> bool {
        let Some(target) = self.armed.take() else {
            return false;
        };
        self.pending = Some(Mapping {
            channel,
            controller,
            target,
        });
        true
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn upsert(mappings: &mut Vec<Mapping>, mapping: Mapping) {
        mappings.retain(|previous| {
            previous.target != mapping.target
                && (previous.channel != mapping.channel
                    || previous.controller != mapping.controller)
        });
        mappings.push(mapping);
        mappings.sort_by_key(|mapping| mapping.target.order());
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, mappings: &mut Vec<Mapping>) {
        if let Some(mapping) = self.pending.take() {
            Self::upsert(mappings, mapping);
        }
        ui.separator();
        ui.label("Learnable performance CC");
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("midi_learn_target")
                .selected_text(self.selected.label())
                .show_ui(ui, |ui| {
                    for target in Target::ALL {
                        ui.selectable_value(&mut self.selected, target, target.label());
                    }
                });
            let button = if self.armed.is_some() {
                "Cancel learn"
            } else {
                "Learn CC"
            };
            if ui.button(button).clicked() {
                self.armed = self.armed.take().is_none().then_some(self.selected);
            }
        });
        if self.armed.is_some() {
            ui.label("Move a knob or fader; its channel and CC will replace conflicting mappings.");
        }
        let mut remove = None;
        for (index, mapping) in mappings.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!(
                    "Ch {:02} CC {:03} → {}",
                    mapping.channel + 1,
                    mapping.controller,
                    mapping.target.label()
                ));
                if ui.small_button("Remove").clicked() {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = remove {
            mappings.remove(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learned_mapping_replaces_target_and_source_conflicts() {
        let mut mappings = vec![
            Mapping { channel: 0, controller: 1, target: Target::Morph },
            Mapping { channel: 1, controller: 2, target: Target::SnapshotA },
        ];
        Learn::upsert(
            &mut mappings,
            Mapping { channel: 0, controller: 1, target: Target::SnapshotB },
        );
        Learn::upsert(
            &mut mappings,
            Mapping { channel: 2, controller: 3, target: Target::SnapshotB },
        );
        assert_eq!(mappings.len(), 2);
        assert!(valid(&mappings));
        assert!(!mappings.iter().any(|mapping| mapping.target == Target::Morph));
        assert_eq!(mappings.iter().filter(|mapping| mapping.target == Target::SnapshotB).count(), 1);
    }

    #[test]
    fn capture_is_modal_and_dispatches_only_matching_channel_and_cc() {
        let mut learn = Learn {
            selected: Target::SnapshotA,
            armed: Some(Target::SnapshotA),
            pending: None,
        };
        assert!(learn.capture(2, 20));
        assert!(!learn.capture(2, 21));
        let mapping = learn.pending.unwrap();
        assert_eq!(mapping.channel, 2);
        assert_eq!(mapping.controller, 20);
        assert_eq!(mapping.target, Target::SnapshotA);
        let mappings = [mapping];
        assert!(action(&mappings, 1, 20, 127).is_none());
        assert!(action(&mappings, 2, 21, 127).is_none());
        assert_eq!(action(&mappings, 2, 20, 127), Some(Action::SnapshotA(MAX_MORPH_SNAPSHOTS as u8 - 1)));
        assert_eq!(action(&mappings, 2, 20, 0), Some(Action::SnapshotA(0)));
    }

    #[test]
    fn rejects_duplicate_targets_sources_and_out_of_range_values() {
        let base = Mapping { channel: 0, controller: 1, target: Target::Morph };
        assert!(valid(&[base]));
        assert!(!valid(&[base, base]));
        assert!(!valid(&[
            base,
            Mapping { channel: 1, controller: 2, target: Target::Morph },
        ]));
        assert!(!valid(&[Mapping { channel: 16, ..base }]));
        assert!(!valid(&[Mapping { controller: 128, ..base }]));
    }
}
