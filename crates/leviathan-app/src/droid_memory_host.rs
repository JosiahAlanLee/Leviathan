// SPDX-License-Identifier: BSD-3-Clause
//! Session-owned rolling Droid audio memory. Allocate only before rendering.
use std::cell::RefCell;

use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::droid_imprint::ImprintAnalyzer;
use leviathan_dsp::droid_memory::{capacity_for_rate, AudioMemory, CaptureMode, MemoryView};
use leviathan_dsp::droid_memory_bank::{self, BankSettings, CaptureSource, Host, BANKS};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    #[default]
    Hold,
    Record,
    Overdub,
}

impl Mode {
    fn runtime(self) -> CaptureMode {
        match self {
            Self::Hold => CaptureMode::Off,
            Self::Record => CaptureMode::Replace,
            Self::Overdub => CaptureMode::Overdub,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Hold => "Hold / freeze",
            Self::Record => "Record",
            Self::Overdub => "Overdub",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Source {
    #[default]
    OwnLane,
    Lane(u8),
    PatchAux,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Bank {
    pub mode: Mode,
    pub source: Source,
    pub retention: f32,
}

impl Default for Bank {
    fn default() -> Self {
        Self {
            mode: Mode::Hold,
            source: Source::OwnLane,
            retention: 64.0 / 127.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    version: u8,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    pub banks: [Bank; BANKS],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 1,
            banks: [Bank::default(); BANKS],
        }
    }
}

impl Settings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_valid(&self) -> bool {
        self.version == 1
            && self.banks.iter().all(|bank| {
                bank.retention.is_finite()
                    && (0.0..=1.0).contains(&bank.retention)
                    && !matches!(bank.source, Source::Lane(lane) if usize::from(lane) >= NUM_LANES)
            })
    }

    pub fn runtime(self) -> droid_memory_bank::Settings {
        droid_memory_bank::Settings {
            banks: core::array::from_fn(|bank| BankSettings {
                mode: self.banks[bank].mode.runtime(),
                source: match self.banks[bank].source {
                    Source::OwnLane => CaptureSource::Lane(bank as u8),
                    Source::Lane(lane) => CaptureSource::Lane(lane),
                    Source::PatchAux => CaptureSource::PatchAux,
                },
                retention: self.banks[bank].retention,
            }),
        }
    }
}

struct Storage {
    memories: [AudioMemory; BANKS],
    samples: Box<[f32]>,
    settings: droid_memory_bank::Settings,
    active: bool,
    clear_epoch: u64,
}

/// Synchronous, single-thread borrows; no lock, allocation or bulk clear on the callback.
pub(crate) struct MemoryHost {
    storage: RefCell<Storage>,
    analyzer: Box<ImprintAnalyzer>,
    capacity: usize,
    rate: f32,
    dc_coef: f32,
}

impl MemoryHost {
    pub fn new(rate: f32) -> Self {
        let rate = if rate.is_finite() && rate >= 8_000.0 {
            rate
        } else {
            48_000.0
        };
        let capacity = capacity_for_rate(rate);
        Self {
            storage: RefCell::new(Storage {
                memories: core::array::from_fn(|_| AudioMemory::new(capacity)),
                samples: vec![0.0; BANKS * capacity].into_boxed_slice(),
                settings: droid_memory_bank::Settings::default(),
                active: false,
                clear_epoch: 0,
            }),
            analyzer: Box::new(ImprintAnalyzer::new()),
            capacity,
            rate,
            dc_coef: 1.0 - (-core::f32::consts::TAU * 12.0 / rate).exp(),
        }
    }

    pub fn set_settings(&self, settings: droid_memory_bank::Settings) {
        if !settings.is_valid() {
            return;
        }
        let mut storage = self.storage.borrow_mut();
        storage.active = settings
            .banks
            .iter()
            .any(|bank| bank.mode != CaptureMode::Off);
        storage.settings = settings;
    }

    pub fn clear(&self, bank: u8) {
        let mut storage = self.storage.borrow_mut();
        if let Some(memory) = storage.memories.get_mut(usize::from(bank)) {
            memory.clear();
            storage.clear_epoch = storage.clear_epoch.wrapping_add(1);
        }
    }

    pub fn clear_all(&self) {
        let mut storage = self.storage.borrow_mut();
        for memory in &mut storage.memories {
            memory.clear();
        }
        storage.clear_epoch = storage.clear_epoch.wrapping_add(1);
    }

    pub fn durations(&self) -> [f32; BANKS] {
        let storage = self.storage.borrow();
        core::array::from_fn(|bank| storage.memories[bank].count() as f32 / self.rate)
    }
}

impl Host for MemoryHost {
    fn with_bank(
        &self,
        bank: usize,
        read: &mut dyn FnMut(MemoryView<'_>, &ImprintAnalyzer, u64) -> f32,
    ) -> f32 {
        let storage = self.storage.borrow();
        let view = storage
            .memories
            .get(bank)
            .map_or_else(MemoryView::empty, |memory| {
                memory.view(&storage.samples[bank * self.capacity..(bank + 1) * self.capacity])
            });
        read(view, &self.analyzer, storage.clear_epoch)
    }

    fn capture_frame(&self, lanes: &[[f32; 2]; NUM_LANES], aux: [f32; 2]) {
        let mut storage = self.storage.borrow_mut();
        if !storage.active {
            return;
        }
        let settings = storage.settings;
        let Storage {
            memories, samples, ..
        } = &mut *storage;
        for (bank, memory) in memories.iter_mut().enumerate() {
            let setting = settings.banks[bank];
            if setting.mode == CaptureMode::Off {
                continue;
            }
            let input = match setting.source {
                CaptureSource::Lane(lane) => {
                    lanes.get(usize::from(lane)).copied().unwrap_or_default()
                }
                CaptureSource::PatchAux => aux,
            };
            // Only the recording is mono. The source stereo lane/return is untouched.
            let mono = 0.5 * (input[0] + input[1]);
            memory.capture(
                &mut samples[bank * self.capacity..(bank + 1) * self.capacity],
                mono,
                setting.mode,
                setting.retention,
                self.dc_coef,
            );
        }
    }
}

#[derive(Default)]
pub(crate) struct MemoryUi {
    open: bool,
    bank: usize,
}

#[derive(Default)]
pub(crate) struct Actions {
    pub changed: bool,
    pub clear: Option<u8>,
}

impl MemoryUi {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn button(&mut self, ui: &mut egui::Ui, lane: Option<usize>) {
        if ui.button("Droid memory…").on_hover_text("Record or freeze the shared two-second banks for Granular memory and Spectral imprint.").clicked() {
            self.open = true;
            if let Some(lane) = lane { self.bank = lane.min(BANKS - 1); }
        }
    }

    pub fn draw(
        &mut self,
        ctx: &egui::Context,
        settings: &mut Settings,
        durations: &[f32; BANKS],
    ) -> Actions {
        let mut actions = Actions::default();
        if !self.open {
            return actions;
        }
        egui::Window::new("Droid memory")
            .open(&mut self.open).default_width(490.0).show(ctx, |ui| {
                ui.small("Eight shared two-second banks. Empty memory is silent. Record a source, then select its bank in a Granular memory or Spectral imprint voice.");
                ui.horizontal_wrapped(|ui| {
                    for bank in 0..BANKS {
                        ui.selectable_value(&mut self.bank, bank, format!("{} · {:.2}s", bank + 1, durations[bank]));
                    }
                });
                let bank = &mut settings.banks[self.bank];
                let before = *bank;
                ui.separator();
                ui.label(format!("Bank {}", self.bank + 1));
                egui::ComboBox::from_id_salt("droid-memory-mode").selected_text(bank.mode.label()).show_ui(ui, |ui| {
                    for mode in [Mode::Hold, Mode::Record, Mode::Overdub] { ui.selectable_value(&mut bank.mode, mode, mode.label()); }
                });
                let source_label = match bank.source {
                    Source::OwnLane => format!("Own lane ({})", self.bank + 1),
                    Source::Lane(lane) => format!("Lane {}", lane + 1),
                    Source::PatchAux => "Modular aux".into(),
                };
                ui.horizontal(|ui| {
                    ui.label("Capture input");
                    egui::ComboBox::from_id_salt("droid-memory-source").selected_text(source_label).show_ui(ui, |ui| {
                        ui.selectable_value(&mut bank.source, Source::OwnLane, format!("Own lane ({})", self.bank + 1));
                        for lane in 0..NUM_LANES { ui.selectable_value(&mut bank.source, Source::Lane(lane as u8), format!("Lane {}", lane + 1)); }
                        ui.selectable_value(&mut bank.source, Source::PatchAux, "Modular aux");
                    });
                });
                ui.add_enabled_ui(bank.mode == Mode::Overdub, |ui| {
                    ui.add(egui::Slider::new(&mut bank.retention, 0.0..=1.0).text("Overdub retention"));
                    ui.small(format!("Retains up to {:.1}% of the old sample when the bank wraps.", 85.0 * bank.retention));
                });
                ui.small("Lane input is after source processing (including Sweep/Splice) and modular returns, before the lane effect strip, EQ/Drive, fader, mute and pan. Modular aux is captured before the master bus. Both use the mono average (L + R) / 2; source stereo is unchanged.");
                if ui.button("Clear this bank").clicked() { actions.clear = Some(self.bank as u8); }
                ui.small("Hold keeps the recorded audio. Stop and transport Reset do not clear banks; active recording continues. Loading a project or restarting audio clears them. Bank audio is session-only. WAV export starts empty and rebuilds memory from the song's saved capture settings.");
                actions.changed = before != *bank;
            });
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_settings_default_roundtrip_and_validation() {
        let defaults: Settings = serde_json::from_str("{}").unwrap();
        assert!(defaults.is_default() && defaults.is_valid());
        for (lane, bank) in defaults.runtime().banks.iter().enumerate() {
            assert_eq!(bank.source, CaptureSource::Lane(lane as u8));
            assert_eq!(bank.mode, CaptureMode::Off);
        }
        let mut settings = defaults;
        settings.banks[6] = Bank {
            mode: Mode::Overdub,
            source: Source::PatchAux,
            retention: 0.8,
        };
        let encoded = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            serde_json::from_str::<Settings>(&encoded).unwrap(),
            settings
        );
        assert!(settings.is_valid());
        settings.banks[6].source = Source::Lane(NUM_LANES as u8);
        assert!(!settings.is_valid());
        settings.banks[6].source = Source::OwnLane;
        settings.banks[6].retention = f32::NAN;
        assert!(!settings.is_valid());
        assert!(serde_json::from_str::<Settings>(r#"{"banks":[{"mode":"unknown"}]}"#).is_err());
    }

    #[test]
    fn all_tracker_and_node_reads_precede_one_shared_capture_write() {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                use leviathan_core::{control::RunMode, CvFrame};
                use leviathan_dsp::patchbay::{
                    PatchCable, PatchDest, PatchGraph, PatchModule, PatchNodeDef, PatchSource,
                };
                use leviathan_dsp::{CaptureSamples, LanePatch, MachineKind, SynthRack};
                use std::cell::Cell;
                struct Observed {
                    memory: MemoryHost,
                    frames: Cell<usize>,
                    reads: RefCell<Vec<(usize, usize, usize)>>,
                }
                impl Host for Observed {
                    fn with_bank(
                        &self,
                        bank: usize,
                        read: &mut dyn FnMut(MemoryView<'_>, &ImprintAnalyzer, u64) -> f32,
                    ) -> f32 {
                        self.memory.with_bank(bank, &mut |memory, analyzer, epoch| {
                            self.reads
                                .borrow_mut()
                                .push((self.frames.get(), bank, memory.count()));
                            read(memory, analyzer, epoch)
                        })
                    }
                    fn capture_frame(&self, lanes: &[[f32; 2]; NUM_LANES], aux: [f32; 2]) {
                        self.memory.capture_frame(lanes, aux);
                        self.frames.set(self.frames.get() + 1);
                    }
                }
                for (ids, reverse) in [([17, 23], false), ([72, 4], true)] {
                    let observed = Observed {
                        memory: MemoryHost::new(8_000.0),
                        frames: Cell::new(0),
                        reads: RefCell::new(Vec::new()),
                    };
                    let mut settings = Settings::default();
                    settings.banks[0].mode = Mode::Record;
                    settings.banks[1] = Bank {
                        mode: Mode::Record,
                        source: Source::PatchAux,
                        ..Default::default()
                    };
                    observed.memory.set_settings(settings.runtime());
                    let mut rack = SynthRack::new(8_000.0);
                    rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::DroidFm));
                    rack.set_lane_patch(1, LanePatch::for_machine(MachineKind::DroidGranular));
                    let patch = crate::patch_host::PatchHostBox::new(8_000.0);
                    let mut graph = PatchGraph::default();
                    graph.node_count = 2;
                    for index in 0..2 {
                        graph.nodes[index] = PatchNodeDef {
                            id: ids[index],
                            pos: [0.0; 2],
                            bypassed: false,
                            run_mode: RunMode::Free,
                            module: PatchModule::DroidGraph {
                                params: leviathan_dsp::droid_graph::Params {
                                    source: if index == 0 {
                                        leviathan_dsp::droid_graph::Source::Granular
                                    } else {
                                        leviathan_dsp::droid_graph::Source::Imprint
                                    },
                                    memory_bank: index as u8,
                                    ..Default::default()
                                },
                            },
                        };
                    }
                    if reverse {
                        graph.nodes.swap(0, 1);
                    }
                    let cables = [
                        PatchCable {
                            source: PatchSource::LaneGate(1),
                            dest: PatchDest::NodeIn {
                                node_id: ids[0],
                                port: 1,
                            },
                        },
                        PatchCable {
                            source: PatchSource::LaneGate(1),
                            dest: PatchDest::NodeIn {
                                node_id: ids[1],
                                port: 1,
                            },
                        },
                        PatchCable {
                            source: PatchSource::NodeOut {
                                node_id: ids[0],
                                port: 0,
                            },
                            dest: PatchDest::MasterAuxReturn,
                        },
                        PatchCable {
                            source: PatchSource::NodeOut {
                                node_id: ids[1],
                                port: 0,
                            },
                            dest: PatchDest::LaneAudioReturn(2),
                        },
                    ];
                    graph.cable_count = cables.len() as u8;
                    graph.cables[..cables.len()].copy_from_slice(&cables);
                    patch.set_graph(&graph).unwrap();
                    let mut cv = CvFrame::default();
                    cv.gate_v[0] = 10.0;
                    cv.gate_v[1] = 10.0;
                    cv.velocity_v[0] = 10.0;
                    cv.velocity_v[1] = 10.0;
                    for frame in 0..2048 {
                        let samples = CaptureSamples {
                            droid_memory: Some(&observed),
                            patch_host: Some(&patch),
                            ..Default::default()
                        };
                        let _ = rack.render_session(&cv, &samples, None);
                        assert_eq!(observed.frames.get(), frame + 1);
                    }
                    let reads = observed.reads.borrow();
                    assert!(
                        reads.len() >= 3 * 2048,
                        "tracker and both nodes must read the shared bank"
                    );
                    for &(frame, bank, count) in reads.iter() {
                        assert_eq!(
                            count, frame,
                            "bank {bank}: reader observed a current-frame write"
                        );
                    }
                    assert!(observed.memory.storage.borrow().samples[..2048]
                        .iter()
                        .any(|value| value.abs() > 0.001));
                    assert!(observed.memory.storage.borrow().samples
                        [observed.memory.capacity..observed.memory.capacity + 2048]
                        .iter()
                        .any(|value| value.abs() > 0.0001));
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn capture_precedes_lane_inserts_pan_fader_and_mute_without_changing_output() {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                use leviathan_core::CvFrame;
                use leviathan_dsp::{CaptureSamples, LanePatch, MachineKind, SynthRack};
                let render = |alter_mix: bool, capture: bool| {
                    let host = MemoryHost::new(8_000.0);
                    let mut settings = Settings::default();
                    settings.banks[0].mode = Mode::Record;
                    host.set_settings(settings.runtime());
                    let mut rack = SynthRack::new(8_000.0);
                    rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::DroidFm));
                    if alter_mix {
                        let mut channels = leviathan_dsp::DEFAULT_LANE_CHANNELS;
                        channels[0].pan = -0.9;
                        channels[0].level = 0.3;
                        rack.set_lane_channels(channels);
                        rack.set_lane_insert(
                            0,
                            leviathan_dsp::LaneInsert {
                                kind: leviathan_dsp::InsertKind::RingMod,
                                mix: 1.0,
                                ..Default::default()
                            },
                        );
                    }
                    let mut cv = CvFrame::default();
                    cv.gate_v[0] = 10.0;
                    cv.velocity_v[0] = 10.0;
                    let mut output = Vec::new();
                    for frame in 0..2048 {
                        if alter_mix && frame == 1024 {
                            rack.set_lane_audible_mask(0);
                        }
                        let inputs = CaptureSamples {
                            droid_memory: capture.then_some(&host as &dyn Host),
                            ..Default::default()
                        };
                        output.push(rack.render_session(&cv, &inputs, None).0);
                    }
                    let recorded = host.storage.borrow().samples[..2048].to_vec();
                    (output, recorded)
                };
                let clean = render(false, true);
                let mixed = render(true, true);
                assert_eq!(
                    clean.0,
                    render(false, false).0,
                    "capture must not alter audible stereo"
                );
                assert_eq!(
                    mixed.0,
                    render(true, false).0,
                    "capture must not alter audible stereo"
                );
                assert_eq!(
                    clean.1, mixed.1,
                    "recorded source must precede insert/fader/pan/mute"
                );
                assert_ne!(clean.0, mixed.0);
                assert!(clean.1.iter().any(|value| value.abs() > 0.01));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn empty_self_capture_cannot_create_audio() {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                use leviathan_core::CvFrame;
                use leviathan_dsp::{CaptureSamples, LanePatch, MachineKind, SynthRack};
                for machine in [MachineKind::DroidGranular, MachineKind::DroidImprint] {
                    let host = MemoryHost::new(8_000.0);
                    let mut settings = Settings::default();
                    settings.banks[0].mode = Mode::Overdub;
                    settings.banks[0].retention = 1.0;
                    host.set_settings(settings.runtime());
                    let mut rack = SynthRack::new(8_000.0);
                    rack.set_lane_patch(0, LanePatch::for_machine(machine));
                    let mut cv = CvFrame::default();
                    cv.gate_v[0] = 10.0;
                    cv.velocity_v[0] = 10.0;
                    for _ in 0..4096 {
                        let samples = CaptureSamples {
                            droid_memory: Some(&host),
                            ..Default::default()
                        };
                        assert_eq!(rack.render_session(&cv, &samples, None).0, (0.0, 0.0));
                    }
                    assert!(host
                        .storage
                        .borrow()
                        .samples
                        .iter()
                        .all(|&value| value == 0.0));
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn capacity_cap_does_not_change_the_stream_rate_or_capture_filter() {
        let host = MemoryHost::new(384_000.0);
        assert_eq!(host.capacity, 384_000);
        assert_eq!(host.rate, 384_000.0);
        assert_eq!(
            host.dc_coef,
            1.0 - (-core::f32::consts::TAU * 12.0 / 384_000.0).exp()
        );
        let mut settings = Settings::default();
        settings.banks[0].mode = Mode::Record;
        host.set_settings(settings.runtime());
        host.capture_frame(&[[0.25; 2]; NUM_LANES], [0.0; 2]);
        assert_eq!(host.durations()[0], 1.0 / 384_000.0);
    }

    #[test]
    fn routing_downmix_hold_and_logical_clear_are_explicit() {
        let host = MemoryHost::new(8_000.0);
        let mut settings = Settings::default();
        settings.banks[0].mode = Mode::Record;
        settings.banks[0].source = Source::Lane(3);
        settings.banks[1].mode = Mode::Record;
        settings.banks[1].source = Source::PatchAux;
        settings.banks[2].mode = Mode::Record;
        settings.banks[2].source = Source::Lane(4);
        host.set_settings(settings.runtime());
        let mut lanes = [[0.0; 2]; NUM_LANES];
        lanes[3] = [0.3, 0.1];
        lanes[4] = [0.4, -0.4];
        host.capture_frame(&lanes, [0.2, 0.2]);
        let first = host.with_bank(0, &mut |memory, _, epoch| {
            assert_eq!(memory.count(), 1);
            assert_eq!(epoch, 0);
            memory.read(0.0)
        });
        assert!(first > 0.0);
        assert_eq!(
            first,
            host.with_bank(1, &mut |memory, _, _| memory.read(0.0))
        );
        assert_eq!(host.with_bank(2, &mut |memory, _, _| memory.read(0.0)), 0.0);
        assert_eq!(host.durations()[3], 0.0);
        host.set_settings(Settings::default().runtime());
        host.capture_frame(&[[1.0; 2]; NUM_LANES], [1.0; 2]);
        assert_eq!(
            host.with_bank(0, &mut |memory, _, _| memory.count() as f32),
            1.0
        );
        host.clear(0);
        host.with_bank(0, &mut |memory, _, epoch| {
            assert_eq!(memory.count(), 0);
            assert_eq!(memory.version(), 1);
            assert_eq!(epoch, 1);
            0.0
        });
        assert_eq!(
            host.with_bank(1, &mut |memory, _, epoch| {
                assert_eq!(epoch, 1);
                memory.count() as f32
            }),
            1.0
        );
        host.clear_all();
        assert_eq!(host.durations(), [0.0; BANKS]);
        host.with_bank(BANKS, &mut |memory, _, epoch| {
            assert_eq!(memory.count(), 0);
            assert_eq!(epoch, 2);
            0.0
        });
    }
}
