use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use leviathan_core::rack_routing::RackRouting;
use leviathan_core::control::{ControlOp, ControlTarget, RunMode};
use leviathan_core::morph::{MorphBank, MorphEntry, MAX_MORPH_SNAPSHOTS, MAX_SNAPSHOT_TARGETS};
use leviathan_core::{
    ChainOverrides, Pattern, PatternChain, LANE_MASK, MAX_CHAIN_ENTRIES,
    MAX_NUDGE, MAX_RETRIG, MAX_SWING, NUM_LANES, ROWS_PER_PATTERN, SOUND_PARAMS,
};
use leviathan_dsp::sampler::{ExtendedMemory, ExtendedSample, SampleBank, SampleRegion, SamplerWindow, EXTENDED_BANKS, EXTENDED_FRAMES, MAX_WAVE_LEN, NUM_BANKS};
use leviathan_dsp::otis_kit::{
    FilterTaper, Lane as KitLane, Slot as KitSlot, VelocityCurve, MAX_FRAMES as MAX_KIT_FRAMES,
    CLASSIC_SLOTS, SLOTS,
};
use leviathan_dsp::lane_fx::{InsertKind, LaneInsert};
use leviathan_dsp::optical_reader::{OpticalMode, OpticalParams};
use leviathan_dsp::{default_lane_patches, echo, esp, BenderParams, DelayMode, LanePatch, LaneSweep, MachineKind};
use leviathan_gpu::optical::{OpticalScanConfig, OpticalScanMode};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

use crate::capture::{Take, MAX_CAPTURE_FRAMES};
use crate::clip_lanes::{ClipLanesFile, Library as ClipLibrary};
use crate::kit::{Kit, KitSample};
use crate::pcm;
use crate::lane_mix::LaneMix;
use crate::shader_bus;
use crate::wav::{sample_peaks, DecodedWav};

pub const PATTERN_BANK_CAPACITY: usize = 64;
pub const MAX_SNAPSHOT_NAME_CHARS: usize = 32;
const PROJECT_VERSION: u32 = 5;
const MAX_GESTURE_BYTES: u64 = crate::gestures::MAX_POINTS as u64 * 128;
const MAX_PROJECT_BYTES: u64 = 8 * 1024 * 1024;
const EXTENDED_PCM_BYTES: u64 = (EXTENDED_BANKS * ((EXTENDED_FRAMES * 2).div_ceil(3) * 4 + 256)) as u64;
const LEGACY_PATTERN_CAPACITY: usize = 16;
const ADDITIONAL_PATTERN_BYTES: u64 = 128 * 1024;

fn visual_mode_free(mode: &RunMode) -> bool { *mode == RunMode::Free }

const fn project_bytes(patterns: usize, extended: bool, impulse: bool) -> u64 {
    MAX_PROJECT_BYTES + patterns.saturating_sub(LEGACY_PATTERN_CAPACITY) as u64 * ADDITIONAL_PATTERN_BYTES
        + if extended { EXTENDED_PCM_BYTES } else { 0 }
        + if impulse { (MAX_CAPTURE_FRAMES * 4).div_ceil(3) as u64 * 4 + 256 } else { 0 }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomShader {
    pub name: String,
    pub wgsl: String,
}
pub struct Project {
    pub bpm: f64,
    pub master_send: f32,
    pub delay_mode: DelayMode,
    pub bender_params: BenderParams,
    pub lane_mix: LaneMix,
    pub lane_patches: [LanePatch; NUM_LANES],
    pub patterns: Vec<Pattern>,
    pub selected_pattern: usize,
    pub chain: PatternChain,
    pub samples: [Option<DecodedWav>; NUM_BANKS],
    pub sample_regions: [SampleRegion; NUM_BANKS],
    pub custom_shader: Option<CustomShader>,
    pub voice_calibration: bool,
    pub instruments: Box<InstrumentSettings>,
}

#[derive(Clone, Default)]
pub struct InstrumentSettings {
    pub supercollider: Option<Box<crate::sc_snapshot::Snapshot>>,
    pub scenes: crate::scenes::Bank,
    pub visual_mode: RunMode,
    pub visual_graph: Option<Box<crate::gpu_view::graph::Settings>>,
    pub clip_lanes: Option<Arc<ClipLibrary>>,
    pub routing: RackRouting,
    pub take: Option<Arc<Take>>,
    pub impulse: Option<Arc<Take>>,
    pub kit: Kit,
    pub echo: echo::Params,
    pub note_gates: NoteGateSettings,
    pub bbus: BbusSettings,
    pub otis: OtisSettings,
    pub oversample: OversampleSettings,
    pub cz: crate::cz_ui::CzSettings,
    pub opm: crate::opm_ui::OpmSettings,
    pub esq1: crate::esq1_ui::Settings,
    pub ion: crate::ion_ui::IonSettings,
    pub jungle: crate::jungle_ui::JungleSettings,
    pub splice: crate::splice_ui::SpliceSettings,
    pub perc: crate::perc_ui::PercSettings,
    pub patch_studio: crate::patch_studio_ui::PatchSettings,
    pub droid_memory: crate::droid_memory_host::Settings,
    pub shader_bus: shader_bus::Patch,
    pub optical_reader: OpticalReaderSettings,
    pub extended_sampler: Option<Arc<ExtendedSampler>>,
    pub sampler_window: SamplerWindow,
    pub lane_sweeps: [Option<LaneSweep>; NUM_LANES],
    pub lane_inserts: [LaneInsert; NUM_LANES],
    pub mastering: Option<Box<crate::mastering::Spec>>,
    pub mixer_eq: leviathan_dsp::eq::MixerEq,
    pub mixer_drive: leviathan_dsp::drive::MixerDrive,
    pub gestures: Arc<crate::gestures::Bank>,
    pub performance_morph: PerformanceMorphSettings,
    pub audio_reactive: bool,
    pub release_spillover: u8,
    pub heavy_calibration: bool,
}

#[derive(Clone, Debug)]
pub struct ExtendedSampler {
    pub enabled: bool,
    pub banks: [Option<DecodedWav>; EXTENDED_BANKS],
    pub regions: [SampleRegion; EXTENDED_BANKS],
}

impl Default for ExtendedSampler {
    fn default() -> Self {
        Self { enabled: true, banks: Default::default(), regions: Default::default() }
    }
}

impl InstrumentSettings {
    pub fn active_extended_sampler(&self) -> Option<&ExtendedSampler> {
        self.extended_sampler.as_deref().filter(|sampler| sampler.enabled)
    }
}

impl ExtendedMemory for ExtendedSampler {
    fn bank(&self, bank: usize) -> Option<ExtendedSample<'_>> {
        let sample = self.banks.get(bank)?.as_ref()?;
        Some(ExtendedSample {
            pcm: &sample.samples,
            c4_rate: sample.c4_rate_hz.clamp(1.0, 192_000.0),
            region: self.regions[bank],
        })
    }
}

/// FS77 and 4-Op FM at 4x with a band-limited Acid saw. Off (the default for
/// projects saved before it) keeps every lane at the original single rate;
/// on oversamples every lane not marked grit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OversampleSettings {
    pub enabled: bool,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    pub grit: [bool; NUM_LANES],
}

impl OversampleSettings {
    pub fn grit_lanes(self) -> u8 {
        if !self.enabled {
            return LANE_MASK;
        }
        self.grit
            .into_iter()
            .enumerate()
            .filter(|&(_, grit)| grit)
            .map(|(lane, _)| 1 << lane)
            .sum()
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// OTIS table set. Off (the default for projects saved before the warm
/// tables) maps TableSel over the four bright tables; on, each band's upper
/// half plays a warm twin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OtisSettings {
    pub warm_tables: bool,
}

impl OtisSettings {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// BBUS register timing. Off (the default for projects saved before it
/// existed) keeps every lane free-running; on restarts the register each
/// note cycle, except on lanes marked grit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BbusSettings {
    pub cycle_lock: bool,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    pub grit: [bool; NUM_LANES],
}

impl BbusSettings {
    pub fn grit_lanes(self) -> u8 {
        if !self.cycle_lock {
            return LANE_MASK;
        }
        self.grit
            .into_iter()
            .enumerate()
            .filter(|&(_, grit)| grit)
            .map(|(lane, _)| 1 << lane)
            .sum()
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoteGateSettings {
    pub enabled: bool,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    pub one_shot: [bool; NUM_LANES],
}

impl NoteGateSettings {
    pub fn release_lanes(self) -> u8 {
        if !self.enabled {
            return 0;
        }
        self.one_shot
            .into_iter()
            .enumerate()
            .filter(|&(_, one_shot)| !one_shot)
            .map(|(lane, _)| 1 << lane)
            .sum()
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpticalReaderMode {
    #[default]
    Slit,
    ContourXy,
    Hybrid,
}

impl OpticalReaderMode {
    pub const ALL: [Self; 3] = [Self::Slit, Self::ContourXy, Self::Hybrid];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Slit => "Optical Slit",
            Self::ContourXy => "Contour X/Y",
            Self::Hybrid => "Hybrid",
        }
    }

    pub const fn to_dsp(self) -> OpticalMode {
        match self {
            Self::Slit => OpticalMode::Slit,
            Self::ContourXy => OpticalMode::ContourXY,
            Self::Hybrid => OpticalMode::Hybrid,
        }
    }

    pub const fn to_scan(self) -> OpticalScanMode {
        match self {
            Self::Slit => OpticalScanMode::Slit,
            Self::ContourXy => OpticalScanMode::ContourXY,
            Self::Hybrid => OpticalScanMode::Hybrid,
        }
    }
}

/// Persistent settings for the clean-room closed-loop visual-to-audio optical reader.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpticalReaderSettings {
    pub enabled: bool,
    pub mode: OpticalReaderMode,
    pub gain: f32,
    pub scan_hz: f32,
    pub tone_hz: f32,
    pub slit_x: f32,
    pub slit_spread: f32,
    pub threshold: f32,
}

impl Default for OpticalReaderSettings {
    fn default() -> Self {
        let d = OpticalParams::default();
        Self {
            enabled: d.enabled,
            mode: OpticalReaderMode::Slit,
            gain: d.gain,
            scan_hz: d.scan_hz,
            tone_hz: d.tone_hz,
            slit_x: d.slit_x,
            slit_spread: d.slit_spread,
            threshold: d.threshold,
        }
    }
}

impl From<OpticalParams> for OpticalReaderSettings {
    fn from(params: OpticalParams) -> Self {
        let params = params.sanitized();
        Self {
            enabled: params.enabled,
            mode: match params.mode {
                OpticalMode::Slit => OpticalReaderMode::Slit,
                OpticalMode::ContourXY => OpticalReaderMode::ContourXy,
                OpticalMode::Hybrid => OpticalReaderMode::Hybrid,
            },
            gain: params.gain,
            scan_hz: params.scan_hz,
            tone_hz: params.tone_hz,
            slit_x: params.slit_x,
            slit_spread: params.slit_spread,
            threshold: params.threshold,
        }
    }
}

impl OpticalReaderSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_valid(&self) -> bool {
        (0.0..=1.0).contains(&self.gain)
            && (20.0..=440.0).contains(&self.scan_hz)
            && (250.0..=8_000.0).contains(&self.tone_hz)
            && (0.0..=1.0).contains(&self.slit_x)
            && (0.0..=0.45).contains(&self.slit_spread)
            && (0.05..=0.95).contains(&self.threshold)
    }

    pub fn to_dsp_params(self) -> OpticalParams {
        OpticalParams {
            enabled: self.enabled,
            mode: self.mode.to_dsp(),
            gain: self.gain,
            scan_hz: self.scan_hz,
            tone_hz: self.tone_hz,
            slit_x: self.slit_x,
            slit_spread: self.slit_spread,
            threshold: self.threshold,
        }
        .sanitized()
    }

    pub fn scan_config(self) -> Option<OpticalScanConfig> {
        self.enabled.then(|| OpticalScanConfig {
            mode: self.mode.to_scan(),
            slit_x: self.slit_x.clamp(0.0, 1.0),
            slit_spread: self.slit_spread.clamp(0.0, 0.45),
            threshold: self.threshold.clamp(0.05, 0.95),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MorphSnapshotFile {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<MorphEntry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceMorphSettings {
    pub active_a: u8,
    pub active_b: u8,
    pub live_morph: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub midi_cc: Option<u8>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub midi_mappings: Vec<crate::midi::learn::Mapping>,
    pub snapshots: [MorphSnapshotFile; MAX_MORPH_SNAPSHOTS],
}

impl Default for PerformanceMorphSettings {
    fn default() -> Self {
        Self {
            active_a: 0,
            active_b: 1,
            live_morph: 0.0,
            midi_cc: None,
            midi_mappings: Vec::new(),
            snapshots: std::array::from_fn(|_| MorphSnapshotFile::default()),
        }
    }
}

impl PerformanceMorphSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn snapshot_label(&self, index: usize) -> String {
        let trimmed = self
            .snapshots
            .get(index)
            .map(|s| s.name.trim())
            .unwrap_or("");
        if trimmed.is_empty() {
            format!("S{}", index + 1)
        } else {
            format!("S{}: {trimmed}", index + 1)
        }
    }

    pub fn is_valid(&self) -> bool {
        if usize::from(self.active_a) >= MAX_MORPH_SNAPSHOTS
            || usize::from(self.active_b) >= MAX_MORPH_SNAPSHOTS
            || !self.live_morph.is_finite()
            || !(0.0..=1.0).contains(&self.live_morph)
            || self.midi_cc.is_some_and(|cc| cc > 127)
            || !crate::midi::learn::valid(&self.midi_mappings)
        {
            return false;
        }
        for snapshot in &self.snapshots {
            if snapshot.name.chars().count() > MAX_SNAPSHOT_NAME_CHARS
                || snapshot.entries.len() > MAX_SNAPSHOT_TARGETS
            {
                return false;
            }
            for (idx, entry) in snapshot.entries.iter().enumerate() {
                if entry.target == ControlTarget::None
                    || matches!(entry.target, ControlTarget::Performance { .. })
                    || !entry.target.is_valid()
                    || !entry.value.is_finite()
                    || !entry.depth.is_finite()
                    || !(0.0..=1.0).contains(&entry.depth)
                {
                    return false;
                }
                let Ok(Some((min, max))) = scalar_target_bounds(entry.target) else {
                    return false;
                };
                if !(min..=max).contains(&entry.value) {
                    return false;
                }
                if snapshot.entries[..idx]
                    .iter()
                    .any(|prev| prev.target == entry.target)
                {
                    return false;
                }
            }
        }
        true
    }

    pub fn to_bank(&self) -> MorphBank {
        let mut bank = MorphBank {
            snapshots: Default::default(),
            active_a: self.active_a.min((MAX_MORPH_SNAPSHOTS - 1) as u8),
            active_b: self.active_b.min((MAX_MORPH_SNAPSHOTS - 1) as u8),
        };
        for (dst, src) in bank.snapshots.iter_mut().zip(&self.snapshots) {
            for (slot, entry) in dst.entries.iter_mut().zip(&src.entries) {
                *slot = entry.sanitized();
            }
        }
        bank
    }
}

pub(crate) fn scalar_target_bounds(target: ControlTarget) -> Result<Option<(f32, f32)>, &'static str> {
    let parameter = target.parameter();
    match target {
        ControlTarget::None => Ok(None),
        ControlTarget::Visual { parameter: 0 } => Ok(None),
        ControlTarget::Visual { .. } => {
            let descriptor = leviathan_gpu::visual_control::VISUAL_PARAMETERS
                .iter()
                .find(|descriptor| descriptor.id == parameter)
                .ok_or("Unknown visual control parameter")?;
            Ok(Some((descriptor.min, descriptor.max)))
        }
        ControlTarget::Patch { .. } | ControlTarget::Voice { .. } if parameter == 0 => Ok(None),
        ControlTarget::Patch { .. }
        | ControlTarget::Voice { .. }
        | ControlTarget::Mixer { .. }
        | ControlTarget::LaneInsert { .. }
        | ControlTarget::Master { .. }
        | ControlTarget::Optical { .. }
        | ControlTarget::Performance { .. } => {
            let descriptor = leviathan_dsp::control::parameter_descriptor(parameter)
                .ok_or("Unknown instrument control parameter")?;
            Ok(Some((descriptor.min, descriptor.max)))
        }
    }
}

impl Project {
    /// The same semantic gate is used after loading and before serializing a
    /// save. Inspect borrowed settings/PCM metadata without encoding and then
    /// decoding a second copy of the project's sample memory.
    fn validate(&self) -> Result<(), String> {
        if let Some(spec) = &self.instruments.mastering {
            spec.validate().map_err(|error| format!("Mastering: {error}"))?;
        }
        if !(40.0..=240.0).contains(&self.bpm) {
            return Err("BPM must be between 40 and 240".into());
        }
        if !(0.0..=1.0).contains(&self.master_send) {
            return Err("Master delay send must be between 0 and 1".into());
        }
        if !self.bender_params.is_valid() {
            return Err("BEND shift, feedback and decay must be between 0 and 1".into());
        }
        if !self.lane_mix.is_valid() {
            return Err("Invalid lane mixer settings".into());
        }
        for (lane, settings) in self.lane_mix.lane_dynamics.iter().enumerate() {
            if let Some(field) = settings.0.invalid_field(lane) {
                return Err(format!("Invalid lane dynamics setting at lane_dynamics[{lane}].{field}"));
            }
        }
        if !(1..=PATTERN_BANK_CAPACITY).contains(&self.patterns.len())
            || self.selected_pattern >= self.patterns.len()
        {
            return Err("Invalid pattern bank or selection".into());
        }
        for (id, pattern) in self.patterns.iter().enumerate() {
            for (column, lane) in pattern.controls.lanes.iter().enumerate() {
                if let Some(phrase) = lane.phrase {
                    for part in [Some(phrase.first), phrase.second].into_iter().flatten() {
                        if usize::from(part.pattern) >= self.patterns.len()
                            || (usize::from(part.pattern), usize::from(part.lane)) == (id, column)
                        {
                            return Err(format!("Invalid phrase address at P{id:02X} C{}", column + 1));
                        }
                    }
                }
            }
            validate_pattern(pattern).map_err(|error| format!("Pattern {id:02X}: {error}"))?;
            if let Some(clips) = &self.instruments.clip_lanes {
                clips.validate_pattern(pattern).map_err(|error| format!("Pattern {id:02X}: {error}"))?;
            }
        }
        if self.chain.as_slice().iter().enumerate().any(|(index, &id)| {
            usize::from(id) >= self.patterns.len()
                || !self.chain.entry_overrides(index).is_some_and(|entry| entry.is_valid())
        }) {
            return Err("Invalid pattern chain or chain entry overrides".into());
        }
        if self.lane_patches.iter().any(|patch| !patch.is_valid()) {
            return Err("Lane patch parameters must be between 0 and 1".into());
        }
        let instruments = &self.instruments;
        if instruments.routing.render_order().is_none() {
            return Err("Invalid or cyclic instrument routing".into());
        }
        if !instruments.cz.is_valid() { return Err("Invalid CZ tone settings".into()); }
        if !instruments.opm.is_valid() { return Err("Invalid OPM settings".into()); }
        if !instruments.esq1.is_valid() { return Err("Invalid ESQ-1 settings".into()); }
        if !instruments.jungle.is_valid() { return Err("Invalid Jungle settings".into()); }
        if !instruments.splice.is_valid() { return Err("Invalid live splice settings".into()); }
        if !instruments.perc.is_valid() { return Err("Invalid percussion model settings".into()); }
        if let Some(s) = &instruments.supercollider {
            s.mask().map_err(|e| e.to_string())?;
        }
        if !instruments.patch_studio.is_valid() {
            if instruments.patch_studio.to_graph().compile_error
                == Some(leviathan_dsp::patchbay::GraphError::DelayCapacity)
            {
                return Err(crate::patch_studio_ui::delay_capacity_message());
            }
            return Err("Invalid modular patchbay settings".into());
        }
        if !instruments.droid_memory.is_valid() { return Err("Invalid Droid memory settings".into()); }
        if !instruments.echo.is_valid() { return Err("Invalid BEND Echo or ESP settings".into()); }
        if !instruments.kit.is_valid() { return Err("Invalid OtisKit controls".into()); }
        for sample in instruments.kit.samples.iter().flatten() {
            if sample.name.is_empty() || sample.name.len() > 256
                || !(1_000..=768_000).contains(&sample.rate)
                || !(2..=MAX_KIT_FRAMES).contains(&sample.pcm.len())
            {
                return Err("OtisKit sample name, rate or frame budget is invalid".into());
            }
        }
        if instruments.impulse.is_none() && self.lane_mix.mix_buses.ir_return.solo {
            return Err("Convolution solo requires an impulse response".into());
        }
        if instruments.impulse.as_deref().is_some_and(|ir| !crate::convolution::valid(ir)) {
            return Err("Invalid convolution response (silent, over 3 seconds or unsupported rate)".into());
        }
        if instruments.take.as_ref().is_some_and(|take| {
            take.rate == 0 || take.frames.is_empty() || take.frames.len() > MAX_CAPTURE_FRAMES
        }) {
            return Err("Invalid capture sample".into());
        }
        if instruments.lane_sweeps.iter().flatten().any(|sweep| !sweep.is_valid()) {
            return Err("Invalid lane sweep period, cutoff or level".into());
        }
        if instruments.lane_inserts.iter().any(|insert| !insert.is_valid()) {
            return Err("Invalid lane FX insert settings".into());
        }
        let drive = instruments.mixer_drive;
        if !drive.master.is_valid() || !drive.echo.is_valid() || drive.lanes.iter().any(|params| !params.is_valid()) {
            return Err("Invalid mixer Drive settings".into());
        }
        if !instruments.mixer_eq.master.is_valid() || instruments.mixer_eq.lanes.iter().any(|eq| !eq.is_valid()) {
            return Err("Invalid mixer EQ frequency, gain or Q".into());
        }
        crate::gestures::validate(&instruments.gestures, &self.chain)?;
        if !instruments.performance_morph.is_valid() {
            return Err("Invalid performance morph settings".into());
        }
        instruments.scenes.validate()?;
        if let Some(graph) = instruments.visual_graph.as_deref() { graph.plan()?; }
        if !instruments.shader_bus.is_valid(self.patterns.len()) {
            return Err("Invalid ByteBus shader route or take".into());
        }
        if !instruments.optical_reader.is_valid() {
            return Err("Invalid optical visual-to-audio reader settings".into());
        }
        validate_sample_trims(&self.sample_regions)?;
        for (bank, sample) in self.samples.iter().enumerate() {
            if let Some(sample) = sample {
                validate_sample_data(sample.samples.len(), sample.original_frames,
                    sample.original_sr, sample.c4_rate_hz, MAX_WAVE_LEN)
                    .map_err(|error| format!("Bank B{bank}: {error}"))?;
            }
        }
        if let Some(sampler) = &instruments.extended_sampler {
            validate_sample_trims(&sampler.regions)?;
            for (bank, sample) in sampler.banks.iter().enumerate() {
                if let Some(sample) = sample {
                    validate_sample_data(sample.samples.len(), sample.original_frames,
                        sample.original_sr, sample.c4_rate_hz, EXTENDED_FRAMES)
                        .map_err(|error| format!("Extended bank B{bank}: {error}"))?;
                }
            }
        }
        if let Some(shader) = &self.custom_shader {
            if shader.name.trim().is_empty() || shader.name.len() > 256 {
                return Err("Invalid custom shader name".into());
            }
            leviathan_gpu::validate_wgsl_contract(&shader.wgsl)?;
        }
        Ok(())
    }

    pub fn sample_bank(&self) -> SampleBank {
        let mut bank = SampleBank::new();
        self.load_sample_bank(&mut bank);
        bank
    }

    pub fn load_sample_bank(&self, bank: &mut SampleBank) {
        for (index, sample) in self.samples.iter().enumerate() {
            if let Some(sample) = sample {
                bank.load_pcm_with_rate(index, &sample.samples, sample.c4_rate_hz);
            }
            bank.set_region(index, self.sample_regions[index]);
        }
    }
}

pub(crate) fn push_blank_pattern(patterns: &mut Vec<Pattern>) {
    let len = patterns.len();
    patterns.reserve(1);
    Pattern::init(&mut patterns.spare_capacity_mut()[0]);
    // SAFETY: reserve made room and init wrote the next element.
    unsafe { patterns.set_len(len + 1) };
}

// Vec::clone can materialize several complete eight-lane scores on the
// stack in debug builds. Write the arrays into the final bank slots instead.
pub(crate) fn copy_pattern_bank(source: &[Pattern]) -> Vec<Pattern> {
    let mut bank = Vec::with_capacity(source.len());
    for Pattern { length, rate, swing, lanes, automation, controls } in source {
        push_blank_pattern(&mut bank);
        let dest = bank.last_mut().unwrap();
        dest.length = *length;
        dest.rate = *rate;
        dest.swing = *swing;
        dest.lanes.copy_from_slice(lanes);
        dest.automation.copy_from_slice(automation);
        dest.controls = *controls;
    }
    bank
}

// Each score occupies a slot in the project's heap allocation while Serde
// reads its lane and control arrays. Passing Patterns through SeqAccess by
// value leaves multiple full copies live in debug builds.
fn read_project_patterns<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Pattern>, D::Error> {
    use serde::de::{DeserializeSeed, Error, IgnoredAny, SeqAccess, Visitor};

    struct PatternSlot<'a>(&'a mut Pattern);

    impl<'de> DeserializeSeed<'de> for PatternSlot<'_> {
        type Value = ();

        fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
            Pattern::deserialize_in_place(deserializer, self.0)
        }
    }

    struct Patterns;

    impl<'de> Visitor<'de> for Patterns {
        type Value = Vec<Pattern>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(formatter, "a pattern bank of at most {PATTERN_BANK_CAPACITY} patterns")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<Pattern>, A::Error> {
            let mut patterns = Vec::new();
            for index in 0..PATTERN_BANK_CAPACITY {
                push_blank_pattern(&mut patterns);
                if seq.next_element_seed(PatternSlot(&mut patterns[index]))?.is_none() {
                    patterns.truncate(index);
                    return Ok(patterns);
                }
            }
            if seq.next_element::<IgnoredAny>()?.is_some() {
                return Err(A::Error::custom("Invalid pattern bank or selection"));
            }
            Ok(patterns)
        }
    }

    deserializer.deserialize_seq(Patterns)
}

#[derive(Serialize, Deserialize)]
struct ProjectFile {
    version: u32,
    bpm: f64,
    #[serde(default)]
    master_send: f32,
    #[serde(default, with = "DelayModeDef")]
    delay_mode: DelayMode,
    #[serde(default, with = "BenderParamsDef")]
    bender_params: BenderParams,
    #[serde(flatten)]
    lane_mix: LaneMix,
    /// Per-lane instrument patches; absent in projects saved before `T15`.
    #[serde(default)]
    lane_patches: Option<StoredLanePatches>,
    #[serde(deserialize_with = "read_project_patterns")]
    patterns: Vec<Pattern>,
    selected_pattern: usize,
    chain: Vec<ChainEntryFile>,
    sample_banks: [Option<SampleFile>; NUM_BANKS],
    #[serde(default)]
    sample_regions: [StoredSampleRegion; NUM_BANKS],
    #[serde(default)]
    custom_shader: Option<CustomShader>,
    #[serde(default)]
    voice_calibration: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mastering: Option<Box<crate::mastering::Spec>>,
    // Serde keeps this field live while decoding the rest of the project.
    #[serde(default, skip_serializing_if = "InstrumentFile::is_default")]
    instruments: Box<InstrumentFile>,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    #[serde(flatten, skip_serializing)]
    unknown_keys: BTreeMap<String, IgnoredAny>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum ChainEntryFile {
    Pattern(u8),
    WithOverrides { pattern: u8, #[serde(flatten)] overrides: ChainOverrides },
}

impl ChainEntryFile {
    fn into_entry(self) -> (u8, ChainOverrides) {
        match self {
            Self::Pattern(pattern) => (pattern, ChainOverrides::default()),
            Self::WithOverrides { pattern, overrides } => (pattern, overrides),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct InstrumentFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    supercollider: Option<Box<crate::sc_snapshot::Snapshot>>,
    #[serde(skip_serializing_if = "crate::scenes::Bank::empty")]
    scenes: crate::scenes::Bank,
    #[serde(skip_serializing_if = "visual_mode_free")]
    visual_mode: RunMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    visual_graph: Option<Box<crate::gpu_view::graph::Settings>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    clip_lanes: Option<ClipLanesFile>,
    routing: RackRouting,
    take: Option<CaptureFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    impulse: Option<CaptureFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kit: Option<KitFile>,
    #[serde(default, with = "EchoParamsDef")]
    echo: echo::Params,
    #[serde(skip_serializing_if = "NoteGateSettings::is_default")]
    note_gates: NoteGateSettings,
    #[serde(skip_serializing_if = "BbusSettings::is_default")]
    bbus: BbusSettings,
    #[serde(skip_serializing_if = "OtisSettings::is_default")]
    otis: OtisSettings,
    #[serde(skip_serializing_if = "OversampleSettings::is_default")]
    oversample: OversampleSettings,
    #[serde(skip_serializing_if = "crate::cz_ui::CzSettings::is_default")]
    cz: Box<crate::cz_ui::CzSettings>,
    #[serde(skip_serializing_if = "crate::opm_ui::OpmSettings::is_default")]
    opm: Box<crate::opm_ui::OpmSettings>,
    #[serde(skip_serializing_if = "crate::esq1_ui::Settings::is_default")]
    esq1: crate::esq1_ui::Settings,
    #[serde(default, skip_serializing_if = "crate::ion_ui::IonFile::is_default")]
    ion: crate::ion_ui::IonFile,
    #[serde(skip_serializing_if = "crate::jungle_ui::JungleSettings::is_default")]
    jungle: crate::jungle_ui::JungleSettings,
    #[serde(skip_serializing_if = "crate::splice_ui::SpliceSettings::is_default")]
    splice: crate::splice_ui::SpliceSettings,
    #[serde(skip_serializing_if = "crate::perc_ui::PercSettings::is_default")]
    perc: Box<crate::perc_ui::PercSettings>,
    #[serde(skip_serializing_if = "crate::patch_studio_ui::PatchSettings::is_default")]
    patch_studio: crate::patch_studio_ui::PatchSettings,
    #[serde(skip_serializing_if = "crate::droid_memory_host::Settings::is_default")]
    droid_memory: crate::droid_memory_host::Settings,
    #[serde(skip_serializing_if = "shader_bus::Patch::is_default")]
    shader_bus: shader_bus::Patch,
    #[serde(skip_serializing_if = "OpticalReaderSettings::is_default")]
    optical_reader: OpticalReaderSettings,
    #[serde(skip_serializing_if = "Option::is_none")]
    extended_sampler: Option<ExtendedSamplerFile>,
    #[serde(with = "SamplerWindowDef", skip_serializing_if = "sampler_window_off")]
    sampler_window: SamplerWindow,
    #[serde(skip_serializing_if = "lane_sweeps_empty", deserialize_with = "leviathan_core::lane_serde::deserialize")]
    lane_sweeps: [Option<StoredLaneSweep>; NUM_LANES],
    #[serde(skip_serializing_if = "lane_inserts_default", deserialize_with = "leviathan_core::lane_serde::deserialize")]
    lane_inserts: [StoredLaneInsert; NUM_LANES],
    #[serde(skip_serializing_if = "crate::eq_file::EqFile::is_default")]
    mixer_eq: Box<crate::eq_file::EqFile>,
    #[serde(skip_serializing_if = "crate::drive_file::DriveFile::is_default")]
    mixer_drive: crate::drive_file::DriveFile,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    gestures: crate::gestures::Bank,
    #[serde(skip_serializing_if = "PerformanceMorphSettings::is_default")]
    performance_morph: Box<PerformanceMorphSettings>,
    #[serde(skip_serializing_if = "is_false")]
    audio_reactive: bool,
    #[serde(skip_serializing_if = "is_zero_mask")]
    release_spillover: u8,
    #[serde(skip_serializing_if = "is_false")]
    heavy_calibration: bool,
}

impl InstrumentFile {
    fn is_default(&self) -> bool {
        self.scenes.empty() && self.visual_mode == RunMode::Free
            && self.visual_graph.is_none()
            && self.clip_lanes.is_none()
            && self.routing == RackRouting::default()
            && self.take.is_none()
            && self.impulse.is_none()
            && self.kit.is_none()
            && self.echo == echo::Params::default()
            && self.note_gates.is_default()
            && self.bbus.is_default()
            && self.otis.is_default()
            && self.oversample.is_default()
            && self.cz.is_default()
            && self.opm.is_default()
            && self.esq1.is_default()
            && self.ion.is_default()
            && self.jungle.is_default()
            && self.splice.is_default()
            && self.perc.is_default()
            && self.supercollider.is_none()
            && self.patch_studio.is_default()
            && self.droid_memory.is_default()
            && self.shader_bus.is_default()
            && self.optical_reader.is_default()
            && self.extended_sampler.is_none()
            && sampler_window_off(&self.sampler_window)
            && lane_sweeps_empty(&self.lane_sweeps)
            && lane_inserts_default(&self.lane_inserts)
            && self.mixer_eq.is_default()
            && self.mixer_drive.is_default()
            && self.gestures.is_empty()
            && self.performance_morph.is_default()
            && !self.audio_reactive
            && is_zero_mask(&self.release_spillover)
            && !self.heavy_calibration
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "SamplerWindow", rename_all = "snake_case")]
enum SamplerWindowDef { Off, Trim, Slices4, Slices8, Slices16 }

fn sampler_window_off(mode: &SamplerWindow) -> bool { *mode == SamplerWindow::Off }

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(remote = "LaneSweep")]
struct LaneSweepDef {
    bars: f32,
    #[serde(default)]
    phase: f32,
    #[serde(default)]
    shape: leviathan_core::modulation::ModulationShape,
    cutoff_hz: Option<[f32; 2]>,
    level: Option<[f32; 2]>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredLaneSweep(#[serde(with = "LaneSweepDef")] LaneSweep);

fn lane_sweeps_empty(sweeps: &[Option<StoredLaneSweep>; NUM_LANES]) -> bool {
    sweeps.iter().all(Option::is_none)
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(remote = "InsertKind", rename_all = "snake_case")]
enum InsertKindDef {
    Off,
    Chorus,
    Phaser,
    RingMod,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(remote = "LaneInsert")]
struct LaneInsertDef {
    #[serde(with = "InsertKindDef")]
    kind: InsertKind,
    mix: f32,
    rate: f32,
    depth: f32,
    tone: f32,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredLaneInsert(#[serde(with = "LaneInsertDef")] LaneInsert);

fn lane_inserts_default(inserts: &[StoredLaneInsert; NUM_LANES]) -> bool {
    inserts.iter().all(|slot| slot.0.is_default())
}

fn is_zero_mask(mask: &u8) -> bool { *mask == 0 }

#[derive(Serialize)]
#[serde(untagged)]
enum CaptureFile {
    Compact { rate: u32, frame_count: usize, pcm_s16le: String },
    Legacy { rate: u32, frames: Vec<[i16; 2]> },
}

impl<'de> Deserialize<'de> for CaptureFile {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Stored {
            rate: u32,
            frame_count: Option<usize>,
            pcm_s16le: Option<String>,
            frames: Option<LegacyPcm>,
        }

        let stored = Stored::deserialize(deserializer)?;
        match (stored.frame_count, stored.pcm_s16le, stored.frames) {
            (Some(frame_count), Some(pcm_s16le), None) => Ok(Self::Compact {
                rate: stored.rate,
                frame_count,
                pcm_s16le,
            }),
            (None, None, Some(LegacyPcm(frames))) => Ok(Self::Legacy {
                rate: stored.rate,
                frames,
            }),
            _ => Err(serde::de::Error::custom("Invalid capture PCM fields")),
        }
    }
}

struct LegacyPcm(Vec<[i16; 2]>);

impl<'de> Deserialize<'de> for LegacyPcm {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Frames;
        impl<'de> serde::de::Visitor<'de> for Frames {
            type Value = LegacyPcm;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("stereo PCM within the capture frame budget")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let limit_error = || serde::de::Error::custom("Capture exceeds its frame budget");
                let known_size = seq.size_hint().unwrap_or(0);
                if known_size > MAX_CAPTURE_FRAMES {
                    return Err(limit_error());
                }
                let mut frames = Vec::with_capacity(known_size);
                while let Some(frame) = seq.next_element()? {
                    if frames.len() == MAX_CAPTURE_FRAMES {
                        return Err(limit_error());
                    }
                    if frames.len() == frames.capacity() {
                        let extra = frames.capacity().max(1024).min(MAX_CAPTURE_FRAMES - frames.len());
                        frames.reserve_exact(extra);
                    }
                    frames.push(frame);
                }
                Ok(LegacyPcm(frames))
            }
        }
        deserializer.deserialize_seq(Frames)
    }
}

impl CaptureFile {
    fn decode(self) -> Result<Arc<Take>, String> {
        let (rate, frames) = match self {
            Self::Compact { rate, frame_count, pcm_s16le } => {
                if rate == 0 { return Err("Invalid capture source rate".into()); }
                (rate, pcm::decode(&pcm_s16le, frame_count, MAX_CAPTURE_FRAMES)?)
            }
            Self::Legacy { rate, frames } => (rate, frames),
        };
        Take::new(rate, frames).ok_or_else(|| "Invalid capture sample".to_string())
    }
}

#[derive(Serialize, Deserialize)]
struct KitFile {
    samples: Vec<Option<KitSampleFile>>,
    params: Vec<StoredSlot>,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    lanes: [StoredKitLane; NUM_LANES],
    #[serde(default, skip_serializing_if = "is_false")]
    expanded: bool,
}

fn is_false(value: &bool) -> bool { !*value }

#[derive(Serialize, Deserialize)]
#[serde(remote = "KitSlot")]
struct KitSlotDef {
    tune: f32,
    decay: f32,
    level: f32,
    filter: f32,
    start: f32,
    reverse: bool,
    #[serde(default, skip_serializing_if = "is_zero_float")]
    pan: f32,
    #[serde(default, skip_serializing_if = "is_zero_mask")]
    round_robin: u8,
    #[serde(default, skip_serializing_if = "is_zero_float")]
    tamer: f32,
}

fn is_zero_float(value: &f32) -> bool { *value == 0.0 }

#[derive(Serialize, Deserialize)]
#[serde(remote = "KitLane")]
struct KitLaneDef {
    bytebus: bool,
    clock: u8,
    drop_samples: bool,
    // Projects saved before the soft curve existed load on the chip curve.
    #[serde(default, with = "VelocityCurveDef", skip_serializing_if = "is_chip_curve")]
    velocity: VelocityCurve,
    // Kits saved before reconstruction and the linear filter taper keep their sound.
    #[serde(default = "legacy_raw_output")]
    raw_output: bool,
    #[serde(default = "legacy_filter_taper", with = "FilterTaperDef")]
    filter_taper: FilterTaper,
}

fn legacy_raw_output() -> bool {
    true
}

fn legacy_filter_taper() -> FilterTaper {
    FilterTaper::Squared
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "FilterTaper")]
enum FilterTaperDef {
    Linear,
    Squared,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "VelocityCurve")]
enum VelocityCurveDef {
    Chip,
    Soft,
}

fn is_chip_curve(curve: &VelocityCurve) -> bool {
    *curve == VelocityCurve::Chip
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct StoredSlot(#[serde(with = "KitSlotDef")] KitSlot);

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredKitLane(#[serde(with = "KitLaneDef")] KitLane);

#[derive(Serialize, Deserialize)]
struct KitSampleFile {
    name: String,
    rate: u32,
    frame_count: usize,
    pcm_s16le: String,
}

impl KitFile {
    fn from_kit(kit: &Kit) -> Option<Self> {
        if !kit.expanded && kit.samples.iter().all(Option::is_none)
            && kit.params == [KitSlot::default(); SLOTS] && kit.lanes == [KitLane::default(); NUM_LANES] {
            return None;
        }
        let extended_data = kit.expanded || kit.samples[CLASSIC_SLOTS..].iter().any(Option::is_some)
            || kit.params[CLASSIC_SLOTS..].iter().any(|&slot| slot != KitSlot::default());
        let count = if extended_data { SLOTS } else { CLASSIC_SLOTS };
        Some(Self {
            samples: kit.samples[..count].iter().map(|slot| slot.as_ref().map(|s| KitSampleFile {
                name: s.name.clone(),
                rate: s.rate,
                frame_count: s.pcm.len(),
                pcm_s16le: pcm::encode(s.pcm.as_chunks::<1>().0),
            })).collect(),
            params: kit.params[..count].iter().copied().map(StoredSlot).collect(),
            lanes: kit.lanes.map(StoredKitLane),
            expanded: kit.expanded,
        })
    }

    fn decode(self) -> Result<Kit, String> {
        if self.samples.len() > SLOTS || self.params.len() > SLOTS {
            return Err("OtisKit supports up to 16 slots".into());
        }
        let mut kit = Kit { lanes: self.lanes.map(|v| v.0), expanded: self.expanded, ..Kit::default() };
        for (dest, source) in kit.params.iter_mut().zip(self.params) { *dest = source.0; }
        let mut count = 0usize;
        for slot in self.samples.iter().flatten() {
            count = count.saturating_add(slot.frame_count);
            if slot.name.is_empty() || slot.name.len() > 256 || !(1_000..=768_000).contains(&slot.rate)
                || slot.frame_count < 2 || count > MAX_KIT_FRAMES {
                return Err("OtisKit sample name, rate or frame budget is invalid".into());
            }
        }
        if !kit.is_valid() {
            return Err("Invalid OtisKit controls".into());
        }
        for (dest, file) in kit.samples.iter_mut().zip(self.samples) {
            if let Some(file) = file {
                let frames = pcm::decode::<1>(&file.pcm_s16le, file.frame_count, MAX_KIT_FRAMES)?;
                let pcm = frames.into_iter().map(|[v]| v).collect();
                *dest = Some(KitSample::new(file.name, file.rate, pcm)?);
            }
        }
        Ok(kit)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "echo::Params")]
struct EchoParamsDef {
    echo_mix: f32,
    space_mix: f32,
    #[serde(default = "default_space_level")]
    space_level: f32,
    time: f32,
    #[serde(with = "EchoSyncDef")]
    sync: echo::Sync,
    ratio: u8,
    feedback: f32,
    tone: f32,
    spread: f32,
    shift_hz: f32,
    shift_in_loop: bool,
    #[serde(with = "EspModeDef")]
    esp: esp::Mode,
    limit_64k: bool,
}

fn default_space_level() -> f32 { echo::Params::default().space_level }

#[derive(Serialize, Deserialize)]
#[serde(remote = "echo::Sync", rename_all = "snake_case")]
enum EchoSyncDef { Free, Transport, ByteBus }

#[derive(Serialize, Deserialize)]
#[serde(remote = "esp::Mode", rename_all = "snake_case")]
enum EspModeDef { Off, Rate336, Rate224, Rate128 }

#[derive(Serialize, Deserialize)]
#[serde(remote = "DelayMode", rename_all = "snake_case")]
enum DelayModeDef {
    Slapback,
    LongPingPong,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "BenderParams")]
struct BenderParamsDef {
    shift_norm: f32,
    feedback: f32,
    decay: f32,
    freeze: bool,
}

/// On-disk form of a `LanePatch`: the machine is stored by its stable slug.
#[derive(Serialize, Deserialize)]
struct StoredLanePatch {
    machine: String,
    params: [f32; SOUND_PARAMS],
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct StoredLanePatches(
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    [StoredLanePatch; NUM_LANES],
);

impl Default for StoredLanePatch {
    fn default() -> Self {
        Self::from(&LanePatch::default())
    }
}

impl From<&LanePatch> for StoredLanePatch {
    fn from(patch: &LanePatch) -> Self {
        Self {
            machine: patch.machine.slug().to_string(),
            params: patch.params,
        }
    }
}

impl StoredLanePatch {
    fn decode(&self) -> Result<LanePatch, String> {
        let machine = MachineKind::from_slug(&self.machine)
            .ok_or_else(|| format!("Unknown lane machine '{}'", self.machine))?;
        let patch = LanePatch {
            machine,
            params: self.params,
        };
        if !patch.is_valid() {
            return Err("Lane patch parameters must be between 0 and 1".to_string());
        }
        Ok(patch)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "SampleRegion")]
struct SampleRegionDef {
    trim_start: f32,
    trim_end: f32,
    loop_enabled: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredSampleRegion(#[serde(with = "SampleRegionDef")] SampleRegion);

#[derive(Serialize, Deserialize)]
struct SampleFile {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pcm: Option<Vec<i16>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frame_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pcm_s16le: Option<String>,
    c4_rate_hz: f32,
    original_frames: usize,
    original_sr: u32,
}

impl From<&DecodedWav> for SampleFile {
    fn from(sample: &DecodedWav) -> Self {
        Self {
            name: sample.name.clone(),
            pcm: None,
            frame_count: Some(sample.samples.len()),
            pcm_s16le: Some(pcm::encode_mono(&sample.samples)),
            c4_rate_hz: sample.c4_rate_hz,
            original_frames: sample.original_frames,
            original_sr: sample.original_sr,
        }
    }
}

impl SampleFile {
    fn decode(self, limit: usize) -> Result<DecodedWav, String> {
        let pcm = match (self.pcm, self.frame_count, self.pcm_s16le) {
            (Some(pcm), None, None) => pcm,
            (None, Some(frames), Some(data)) => pcm::decode::<1>(&data, frames, limit)?.into_flattened(),
            _ => return Err("Provide pcm or frame_count and pcm_s16le".into()),
        };
        validate_sample_data(pcm.len(), self.original_frames, self.original_sr, self.c4_rate_hz, limit)?;
        let peaks = sample_peaks(&pcm);
        Ok(DecodedWav {
            name: self.name,
            samples: Arc::from(pcm),
            c4_rate_hz: self.c4_rate_hz,
            original_frames: self.original_frames,
            original_sr: self.original_sr,
            peaks,
        })
    }
}

fn validate_sample_data(frames: usize, original_frames: usize, original_sr: u32,
    c4_rate_hz: f32, limit: usize) -> Result<(), String>
{
    if !(2..=limit).contains(&frames) || original_frames < frames || original_sr == 0
        || !c4_rate_hz.is_finite() || c4_rate_hz <= 0.0
    {
        return Err("Invalid sample bank data".into());
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct ExtendedSamplerFile {
    #[serde(default = "extended_enabled")]
    enabled: bool,
    banks: Vec<Option<SampleFile>>,
    #[serde(default)]
    regions: Vec<StoredSampleRegion>,
}

fn extended_enabled() -> bool { true }

impl ExtendedSamplerFile {
    fn decode(self) -> Result<Arc<ExtendedSampler>, String> {
        if self.banks.len() > EXTENDED_BANKS || self.regions.len() > EXTENDED_BANKS {
            return Err("Extended VarSampler supports up to 16 banks".into());
        }
        let mut sampler = ExtendedSampler { enabled: self.enabled, ..ExtendedSampler::default() };
        for (index, (dest, source)) in sampler.banks.iter_mut().zip(self.banks).enumerate() {
            *dest = source.map(|sample| sample.decode(EXTENDED_FRAMES)).transpose()
                .map_err(|error| format!("Extended bank B{index}: {error}"))?;
        }
        for (dest, region) in sampler.regions.iter_mut().zip(self.regions) {
            *dest = region.0;
        }
        validate_sample_trims(&sampler.regions)?;
        Ok(Arc::new(sampler))
    }
}

impl From<&ExtendedSampler> for ExtendedSamplerFile {
    fn from(sampler: &ExtendedSampler) -> Self {
        Self {
            enabled: sampler.enabled,
            banks: sampler.banks.iter().map(|slot| slot.as_ref().map(SampleFile::from)).collect(),
            regions: sampler.regions.iter().copied().map(StoredSampleRegion).collect(),
        }
    }
}

impl ProjectFile {
    #[cfg(test)]
    fn into_project(self) -> Result<Project, String> {
        self.into_project_at(None)
    }

    fn into_project_at(self, path: Option<&Path>) -> Result<Project, String> {
        if !(1..=PROJECT_VERSION).contains(&self.version) {
            return Err(format!("Unsupported project version {}", self.version));
        }
        let mut routing = self.instruments.routing;
        normalize_legacy_trim(&mut routing.region);
        let echo = self.instruments.echo;
        let kit = self.instruments.kit.map(KitFile::decode).transpose()?.unwrap_or_default();
        let take = self.instruments.take.map(CaptureFile::decode).transpose()?;
        let lane_sweeps = self.instruments.lane_sweeps.map(|slot| slot.map(|stored| stored.0));
        let lane_inserts = self.instruments.lane_inserts.map(|stored| stored.0);
        let mut lane_patches = default_lane_patches();
        if let Some(stored) = &self.lane_patches {
            for (patch, stored) in lane_patches.iter_mut().zip(&stored.0) {
                *patch = stored.decode()?;
            }
        }
        if !(1..=PATTERN_BANK_CAPACITY).contains(&self.patterns.len())
            || self.selected_pattern >= self.patterns.len()
        {
            return Err("Invalid pattern bank or selection".to_string());
        }
        if self.chain.len() > MAX_CHAIN_ENTRIES {
            return Err("Invalid pattern chain".to_string());
        }
        let mut chain = PatternChain::default();
        for entry in self.chain {
            let (id, overrides) = entry.into_entry();
            if usize::from(id) >= self.patterns.len() || !chain.push_with_overrides(id, overrides) {
                return Err("Invalid pattern chain or chain entry overrides".into());
            }
        }
        let mut samples = core::array::from_fn(|_| None);
        let mut sample_regions = self.sample_regions.map(|region| region.0);
        for region in &mut sample_regions {
            normalize_legacy_trim(region);
        }
        for (bank, sample) in self.sample_banks.into_iter().enumerate() {
            samples[bank] = sample
                .map(|sample| sample.decode(MAX_WAVE_LEN))
                .transpose()
                .map_err(|error| format!("Bank B{bank}: {error}"))?;
        }
        let project = Project {
            bpm: self.bpm,
            master_send: self.master_send,
            delay_mode: self.delay_mode,
            bender_params: self.bender_params,
            lane_mix: self.lane_mix,
            lane_patches,
            patterns: self.patterns,
            selected_pattern: self.selected_pattern,
            chain,
            samples,
            sample_regions,
            custom_shader: self.custom_shader,
            voice_calibration: self.voice_calibration,
            instruments: Box::new(InstrumentSettings {
                scenes: self.instruments.scenes,
                visual_mode: self.instruments.visual_mode,
                visual_graph: self.instruments.visual_graph.map(|mut graph| {
                    if let Some(path) = path {
                        graph.resolve_media(path);
                    }
                    graph
                }),
                clip_lanes: self.instruments.clip_lanes.map(|file| {
                    let path = path.ok_or("Clip lanes require a project file path to find their WAVs")?;
                    ClipLibrary::load(file, path).map(Arc::new)
                }).transpose()?,
                routing,
                impulse: self.instruments.impulse.map(CaptureFile::decode).transpose()?,
                take,
                kit,
                echo,
                note_gates: self.instruments.note_gates,
                bbus: self.instruments.bbus,
                otis: self.instruments.otis,
                oversample: self.instruments.oversample,
                cz: *self.instruments.cz,
                opm: *self.instruments.opm,
                esq1: self.instruments.esq1,
                ion: crate::ion_ui::IonSettings::from_file(&self.instruments.ion).ok_or("Invalid Ion program")?,
                jungle: self.instruments.jungle,
                splice: self.instruments.splice,
                perc: *self.instruments.perc,
                supercollider: self.instruments.supercollider,
                patch_studio: self.instruments.patch_studio,
                droid_memory: self.instruments.droid_memory,
                shader_bus: self.instruments.shader_bus,
                optical_reader: self.instruments.optical_reader,
                extended_sampler: self.instruments.extended_sampler.map(ExtendedSamplerFile::decode).transpose()?,
                sampler_window: self.instruments.sampler_window,
                lane_sweeps,
                lane_inserts,
                mastering: self.mastering,
                mixer_eq: self.instruments.mixer_eq.as_ref().into(),
                mixer_drive: (&self.instruments.mixer_drive).into(),
                gestures: Arc::new(self.instruments.gestures),
                performance_morph: *self.instruments.performance_morph,
                audio_reactive: self.instruments.audio_reactive,
                release_spillover: self.instruments.release_spillover,
                heavy_calibration: self.instruments.heavy_calibration,
            }),
        };
        project.validate()?;
        Ok(project)
    }
}

// Before trim ordering was validated, an in-bounds inversion played
// one frame at trim_start. Keep that slice when opening older saves.
fn normalize_legacy_trim(region: &mut SampleRegion) {
    if (0.0..=1.0).contains(&region.trim_start)
        && (0.0..=1.0).contains(&region.trim_end)
        && region.trim_start > region.trim_end
    {
        region.trim_end = region.trim_start;
    }
}

fn validate_sample_trims(regions: &[SampleRegion]) -> Result<(), String> {
    for (bank, region) in regions.iter().enumerate() {
        if !region.is_valid() {
            return Err(format!("Bank B{bank}: invalid sample trim"));
        }
    }
    Ok(())
}

pub(crate) fn validate_pattern(pattern: &Pattern) -> Result<(), &'static str> {
    if !pattern.controls.is_valid() {
        return Err("Invalid control lane, duplicate target, or control event");
    }
    for lane in &pattern.controls.lanes {
        if lane.target == ControlTarget::None { continue; }
        let bounds = scalar_target_bounds(lane.target)?;
        for cell in &lane.cells {
            if let Some([lower, upper]) = cell.value_range() {
                let (min, max) = bounds.ok_or("A value requires a scalar control target")?;
                if lower < min || upper > max { return Err("Control value is outside the parameter range"); }
            }
            if cell.op == ControlOp::Trigger && matches!(lane.target, ControlTarget::Visual { .. }) {
                return Err("Visual controls support Reset, not Trigger");
            }
        }
    }
    if !(1..=ROWS_PER_PATTERN).contains(&pattern.length) {
        return Err("Invalid pattern length");
    }
    if !(0.5..=MAX_SWING).contains(&pattern.swing) {
        return Err("Pattern swing must be between 50% and 75%");
    }
    for cell in pattern.lanes.iter().flatten() {
        if cell.midi > 127
            || cell.velocity > 127
            || cell.probability > 100
            || !(0.0..=1.0).contains(&cell.gate_fraction)
        {
            return Err("Invalid note cell");
        }
        if !(-MAX_NUDGE..=MAX_NUDGE).contains(&cell.micro_offset)
            || !(1..=MAX_RETRIG).contains(&cell.retrig)
        {
            return Err("Invalid step nudge or retrigger count");
        }
        if !MachineKind::is_step_lock_valid(cell.lock.machine)
            || cell.lock.mask > 0xff
            || cell.lock.values.iter().any(|value| !value.is_finite())
            || !cell.mix.is_valid()
        {
            return Err("Invalid sound lock");
        }
    }
    for row in &pattern.automation {
        if !(0.0..=1.0).contains(&row.z)
            || !(-1.0..=1.0).contains(&row.roll)
            || !(0.0..=1.0).contains(&row.feedback)
        {
            return Err("Invalid visual automation");
        }
    }
    Ok(())
}

pub fn load(path: &Path) -> Result<Project, String> {
    decode_file(&read_project_bytes(path)?)?.into_project_at(Some(path))
}

#[cfg(not(target_os = "android"))]
pub struct PaddedArray {
    pub path: String,
    pub actual: usize,
    pub full: usize,
}

#[cfg(not(target_os = "android"))]
pub fn load_for_validation(
    path: &Path,
) -> Result<(Project, usize, Vec<PaddedArray>, Vec<String>), String> {
    let bytes = read_project_bytes(path)?;
    let mut file = decode_file(&bytes)?;
    let lane_count = if file.version < PROJECT_VERSION { leviathan_core::LEGACY_NUM_LANES } else { NUM_LANES };
    let unknown_keys = std::mem::take(&mut file.unknown_keys).into_keys().collect();
    let project = file.into_project_at(Some(path))?;
    Ok((project, lane_count, padded_arrays(&bytes)?, unknown_keys))
}

fn read_project_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take((project_bytes(PATTERN_BANK_CAPACITY, true, true) + MAX_GESTURE_BYTES) + 1).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

#[cfg(not(target_os = "android"))]
fn padded_arrays(bytes: &[u8]) -> Result<Vec<PaddedArray>, String> {
    use leviathan_core::control::MAX_CONTROL_LANES;

    // Revisit only the authored lengths for diagnostics. The project loader
    // keeps no metadata about implicit defaults in its runtime arrays.
    #[derive(Deserialize)]
    struct Layout { patterns: Vec<PatternLayout> }
    #[derive(Deserialize)]
    struct PatternLayout { automation: Vec<IgnoredAny>, controls: Option<ControlsLayout> }
    #[derive(Deserialize)]
    struct ControlsLayout { lanes: Option<Vec<ColumnLayout>> }
    #[derive(Deserialize)]
    struct ColumnLayout { cells: Option<Vec<IgnoredAny>> }

    let layout: Layout = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    let mut padded = Vec::new();
    for (index, pattern) in layout.patterns.into_iter().enumerate() {
        let actual = pattern.automation.len();
        if actual < ROWS_PER_PATTERN {
            padded.push(PaddedArray { path: format!("patterns[{index}].automation"), actual, full: ROWS_PER_PATTERN });
        }
        if let Some(lanes) = pattern.controls.and_then(|controls| controls.lanes) {
            if lanes.len() < MAX_CONTROL_LANES {
                padded.push(PaddedArray { path: format!("patterns[{index}].controls.lanes"), actual: lanes.len(), full: MAX_CONTROL_LANES });
            }
            for (column, lane) in lanes.into_iter().enumerate() {
                if let Some(cells) = lane.cells.filter(|cells| cells.len() < ROWS_PER_PATTERN) {
                    padded.push(PaddedArray {
                        path: format!("patterns[{index}].controls.lanes[{column}].cells"),
                        actual: cells.len(), full: ROWS_PER_PATTERN,
                    });
                }
            }
        }
    }
    Ok(padded)
}

#[cfg(test)]
pub fn decode(bytes: &[u8]) -> Result<Project, String> {
    decode_file(bytes)?.into_project()
}

fn gesture_bytes(bank: &crate::gestures::Bank) -> u64 {
    (bank.iter().map(Vec::len).sum::<usize>() as u64 * 128).min(MAX_GESTURE_BYTES)
}

fn decode_file(bytes: &[u8]) -> Result<ProjectFile, String> {
    if bytes.len() as u64 > (project_bytes(PATTERN_BANK_CAPACITY, true, true) + MAX_GESTURE_BYTES) {
        return Err("Project exceeds the maximum size limit".into());
    }
    let file: ProjectFile = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    if file.instruments.gestures.len() > MAX_CHAIN_ENTRIES ||
        file.instruments.gestures.iter().map(Vec::len).sum::<usize>() > crate::gestures::MAX_POINTS {
        return Err("Oversized performance gesture bank".into());
    }
    if bytes.len() as u64 > project_bytes(file.patterns.len(), file.instruments.extended_sampler.is_some(), file.instruments.impulse.is_some()) + gesture_bytes(&file.instruments.gestures) {
        return Err("Project exceeds its size limit".into());
    }
    Ok(file)
}

pub fn save(path: &Path, project: Project) -> Result<(), String> {
    let bytes = encode_at(project, Some(path))?;
    atomic_write(path, &bytes).map_err(|error| error.to_string())
}

pub fn encode(project: Project) -> Result<Vec<u8>, String> {
    encode_at(project, None)
}

fn encode_at(mut project: Project, path: Option<&Path>) -> Result<Vec<u8>, String> {
    project.validate()?;
    let gestures = crate::gestures::compact(&project.instruments.gestures, &mut project.chain);
    let project = ProjectFile {
        unknown_keys: Default::default(),
        version: PROJECT_VERSION,
        bpm: project.bpm,
        master_send: project.master_send,
        delay_mode: project.delay_mode,
        bender_params: project.bender_params,
        lane_mix: project.lane_mix,
        lane_patches: Some(StoredLanePatches(
            project.lane_patches.each_ref().map(StoredLanePatch::from),
        )),
        patterns: project.patterns,
        selected_pattern: project.selected_pattern,
        chain: project.chain.as_slice().iter().enumerate().map(|(index, &pattern)| {
            let overrides = project.chain.entry_overrides(index).unwrap_or_default();
            if overrides == ChainOverrides::default() {
                ChainEntryFile::Pattern(pattern)
            } else {
                ChainEntryFile::WithOverrides { pattern, overrides }
            }
        }).collect(),
        sample_banks: core::array::from_fn(|bank| {
            project.samples[bank].as_ref().map(SampleFile::from)
        }),
        sample_regions: project.sample_regions.map(StoredSampleRegion),
        custom_shader: project.custom_shader,
        voice_calibration: project.voice_calibration,
        mastering: project.instruments.mastering,
        instruments: Box::new(InstrumentFile {
            scenes: project.instruments.scenes,
            visual_mode: project.instruments.visual_mode,
            visual_graph: project.instruments.visual_graph.map(|mut graph| {
                if let Some(path) = path {
                    graph.relative_media(path);
                }
                graph
            }),
            clip_lanes: project.instruments.clip_lanes.as_deref()
                .map(|clips| clips.file_for(path)).transpose()?,
            routing: project.instruments.routing,
            impulse: project.instruments.impulse.as_deref().map(|take| CaptureFile::Compact {
                rate: take.rate,
                frame_count: take.frames.len(),
                pcm_s16le: pcm::encode(&take.frames),
            }),
            take: project.instruments.take.as_deref().map(|take| CaptureFile::Compact {
                rate: take.rate,
                frame_count: take.frames.len(),
                pcm_s16le: pcm::encode(&take.frames),
            }),
            kit: KitFile::from_kit(&project.instruments.kit),
            echo: project.instruments.echo,
            note_gates: project.instruments.note_gates,
            bbus: project.instruments.bbus,
            otis: project.instruments.otis,
            oversample: project.instruments.oversample,
            cz: Box::new(project.instruments.cz),
            opm: Box::new(project.instruments.opm),
            esq1: project.instruments.esq1,
            ion: project.instruments.ion.to_file(),
            jungle: project.instruments.jungle,
            splice: project.instruments.splice,
            perc: Box::new(project.instruments.perc),
            supercollider: project.instruments.supercollider,
            patch_studio: project.instruments.patch_studio,
            droid_memory: project.instruments.droid_memory,
            shader_bus: project.instruments.shader_bus,
            optical_reader: project.instruments.optical_reader,
            extended_sampler: project.instruments.extended_sampler.as_deref().map(ExtendedSamplerFile::from),
            sampler_window: project.instruments.sampler_window,
            lane_sweeps: project.instruments.lane_sweeps.map(|slot| slot.map(StoredLaneSweep)),
            lane_inserts: project.instruments.lane_inserts.map(StoredLaneInsert),
            mixer_eq: Box::new(project.instruments.mixer_eq.into()),
            mixer_drive: project.instruments.mixer_drive.into(),
            gestures,
            performance_morph: Box::new(project.instruments.performance_morph),
            audio_reactive: project.instruments.audio_reactive,
            release_spillover: project.instruments.release_spillover,
            heavy_calibration: project.instruments.heavy_calibration,
        }),
    };
    let mut bytes = serde_json::to_vec(&project).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    let size_limit = project_bytes(project.patterns.len(), project.instruments.extended_sampler.is_some(), project.instruments.impulse.is_some()) + gesture_bytes(&project.instruments.gestures);
    if bytes.len() as u64 > size_limit {
        return Err("Project exceeds its size limit".into());
    }
    Ok(bytes)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let (temporary, mut file) = loop {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(".leviathan-{}-{id}.tmp", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_core::{AutomationRow, FillCondition, NoteCell, PlaybackRate, SoundLock};

    fn control_project() -> Project {
        Project { bpm: 120.0, master_send: 0.0, delay_mode: Default::default(),
            bender_params: Default::default(), lane_mix: Default::default(),
            lane_patches: default_lane_patches(), patterns: vec![Pattern::default()],
            selected_pattern: 0, chain: Default::default(), samples: Default::default(),
            sample_regions: Default::default(), custom_shader: None, voice_calibration: false,
            instruments: Default::default() }
    }

    #[test]
    fn kinetic_project_keeps_the_drive_cable_and_mesh() {
        let bytes = include_bytes!("../../../examples/kinetic-sculpture.leviathan.json");
        let demo = decode(bytes).unwrap();
        let patch = demo.instruments.patch_studio.clone();
        let restored = decode(&encode(demo).unwrap()).unwrap();
        assert_eq!(restored.instruments.patch_studio, patch);
        let graph = patch.to_graph();
        assert_eq!(graph.cable_count, 2);
        assert!(graph.compile_error.is_none());
        let json: serde_json::Value = serde_json::from_slice(&encode(restored).unwrap()).unwrap();
        assert_eq!(json["instruments"]["visual_graph"]["meshes"][0]["model"], "Kinetic");
        let mut invalid = json;
        invalid["instruments"]["patch_studio"]["nodes"][0]["module"]["rate"] = 0.into();
        assert!(decode(&serde_json::to_vec(&invalid).unwrap()).is_err());
    }

    #[test]
    fn double_helix_project_keeps_the_rotation_cable_and_mesh() {
        let bytes = include_bytes!("../../../examples/double-helix.leviathan.json");
        let demo = decode(bytes).unwrap();
        let patch = demo.instruments.patch_studio.clone();
        let restored = decode(&encode(demo).unwrap()).unwrap();
        assert_eq!(restored.instruments.patch_studio, patch);
        let graph = patch.to_graph();
        assert_eq!(graph.cable_count, 2);
        assert!(graph.compile_error.is_none());
        let json: serde_json::Value = serde_json::from_slice(&encode(restored).unwrap()).unwrap();
        assert_eq!(json["instruments"]["visual_graph"]["meshes"][0]["model"], "Helix");
        let mut invalid = json;
        invalid["instruments"]["patch_studio"]["nodes"][0]["module"]["stride"] = 0.into();
        assert!(decode(&serde_json::to_vec(&invalid).unwrap()).is_err());
    }

    #[test]
    fn lane_dynamics_loads_and_saves_only_zero_based_sidechain_keys() {
        use serde_json::{json, Value};

        let mut project = control_project();
        project.lane_mix.lane_dynamics[1].0.sidechain_from_lane = Some(0);
        let bytes = encode(project).unwrap();
        let mut json: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["lane_dynamics"][1]["sidechain_from_lane"], 0);
        assert!(json["lane_dynamics"][1].get("sidechain_lane").is_none());
        assert_eq!(decode(&bytes).unwrap().lane_mix.lane_dynamics[1].0.sidechain_from_lane, Some(0));

        for old in [json!({"sidechain_lane": 2}), json!({"sidechain_lane": null, "sidechain_from_lane": 0})] {
            json["lane_dynamics"][1] = old;
            let error = decode(&serde_json::to_vec(&json).unwrap()).err().unwrap();
            assert!(error.contains("`sidechain_lane` is obsolete"), "{error}");
            assert!(error.contains("Use zero-based `sidechain_from_lane`"), "{error}");
        }

        for (settings, field) in [
            (json!({"sidechain_from_lane": 1}), "sidechain_from_lane"),
            (json!({"sidechain_from_lane": NUM_LANES}), "sidechain_from_lane"),
            (json!({"high_pass": {"slope_db_per_octave": 18}}), "high_pass.slope_db_per_octave"),
            (json!({"compressor": {"ratio": 0.5}}), "compressor.ratio"),
            (json!({"width": {"crossover_hz": 0}}), "width.crossover_hz"),
        ] {
            json["lane_dynamics"][1] = settings;
            let error = decode(&serde_json::to_vec(&json).unwrap()).err().unwrap();
            assert_eq!(error, format!("Invalid lane dynamics setting at lane_dynamics[1].{field}"));
        }
    }

    #[test]
    fn unicode_snapshot_names_save_and_reopen_at_the_ui_character_limit() {
        let path = std::env::temp_dir().join(format!(
            "leviathan-unicode-snapshot-{}.json", std::process::id()
        ));
        for name in ["é".repeat(17), "é".repeat(MAX_SNAPSHOT_NAME_CHARS),
            "🎛".repeat(MAX_SNAPSHOT_NAME_CHARS)]
        {
            let mut project = control_project();
            project.patterns[0].lanes[2][7].active = true;
            project.patterns[0].lanes[2][7].midi = 73;
            project.instruments.performance_morph.snapshots[1].name = name.clone();
            save(&path, project).unwrap();
            let restored = load(&path).unwrap();
            assert_eq!(restored.instruments.performance_morph.snapshots[1].name, name);
            assert_eq!(restored.patterns[0].lanes[2][7].midi, 73);
            assert!(restored.patterns[0].lanes[2][7].active);
        }
        let previous = fs::read(&path).unwrap();
        let mut too_long = control_project();
        too_long.instruments.performance_morph.snapshots[1].name =
            "é".repeat(MAX_SNAPSHOT_NAME_CHARS + 1);
        assert!(save(&path, too_long).unwrap_err().contains("morph"));
        assert_eq!(fs::read(&path).unwrap(), previous);
        assert!(load(&path).is_ok());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn invalid_session_saves_preserve_the_previous_loadable_file() {
        let path = std::env::temp_dir().join(format!(
            "leviathan-safe-save-{}.json", std::process::id()
        ));
        save(&path, control_project()).unwrap();
        let previous = fs::read(&path).unwrap();
        // These states used to bypass encode's partial validation. Check the
        // externally important contract: failed Save leaves the good file intact.
        let cases: &[(&str, fn(&mut Project))] = &[
            ("tempo", |p| p.bpm = f64::NAN),
            ("master send", |p| p.master_send = 1.1),
            ("BEND", |p| p.bender_params.feedback = f32::INFINITY),
            ("mixer", |p| p.lane_mix.channels[0].0.pan = 2.0),
            ("base patch", |p| p.lane_patches[0].params[0] = f32::NAN),
            ("selection", |p| p.selected_pattern = 1),
            ("empty bank", |p| p.patterns.clear()),
            ("chain reference", |p| { assert!(p.chain.push(1)); }),
            ("patch settings", |p| p.instruments.patch_studio.aux_gain = f32::NAN),
            ("Droid memory", |p| p.instruments.droid_memory.banks[0].retention = f32::NAN),
            ("CZ-5000 layer", |p| p.instruments.cz.extensions[0].tone_b_mix = f32::NAN),
            ("MN3209 chorus", |p| p.instruments.cz.extensions[0].chorus.0.depth = 1.1),
            ("ESQ-1 patch", |p| p.instruments.esq1.patch.oscs[0].wave = 32),
            ("ESQ-1 performance", |p| p.instruments.esq1.performance[1] = f32::NAN),
            ("lane insert", |p| p.instruments.lane_inserts[0].mix = 1.1),
            ("morph", |p| p.instruments.performance_morph.live_morph = f32::NAN),
            ("optical", |p| p.instruments.optical_reader.scan_hz = 1.0),
            ("sample metadata", |p| {
                p.samples[0] = Some(DecodedWav {
                    name: "test.wav".into(), samples: Arc::from([0i16, 1]),
                    c4_rate_hz: 48_000.0, original_frames: 2, original_sr: 0,
                    peaks: [0.0; 64],
                });
            }),
            ("extended sample metadata", |p| {
                let mut sampler = ExtendedSampler::default();
                sampler.banks[0] = Some(DecodedWav {
                    name: "test.wav".into(), samples: Arc::from([0i16, 1]),
                    c4_rate_hz: f32::NAN, original_frames: 2, original_sr: 48_000,
                    peaks: [0.0; 64],
                });
                p.instruments.extended_sampler = Some(Arc::new(sampler));
            }),
            ("capture metadata", |p| {
                let mut take = Take::new(48_000, vec![[0, 0]; 2]).unwrap();
                Arc::get_mut(&mut take).unwrap().rate = 0;
                p.instruments.take = Some(take);
            }),
            ("kit metadata", |p| {
                let mut sample = KitSample::new("test.wav".into(), 48_000, vec![0; 2]).unwrap();
                Arc::get_mut(&mut sample).unwrap().name.clear();
                p.instruments.kit.samples[0] = Some(sample);
            }),
            ("shader contract", |p| {
                p.custom_shader = Some(CustomShader { name: "bad.wgsl".into(), wgsl: "invalid".into() });
            }),
        ];
        for &(label, corrupt) in cases {
            let mut project = control_project();
            corrupt(&mut project);
            assert!(save(&path, project).is_err(), "invalid {label} saved");
            assert_eq!(fs::read(&path).unwrap(), previous, "{label} replaced the valid save");
            assert!(load(&path).is_ok(), "previous save must still open after {label}");
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn media_paths_are_saved_relative_to_the_project_and_resolved_on_load() {
        let dir = std::env::temp_dir().join(format!("leviathan-media-project-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("media")).unwrap();
        let dir = crate::gpu_view::graph::media::canonical(&dir).unwrap();
        // Absolute on every platform, and outside the project's folder.
        let elsewhere = dir.parent().unwrap().join("elsewhere-sky.png");
        let graph_in = |dir: &std::path::Path| -> crate::gpu_view::graph::Settings {
            serde_json::from_value(serde_json::json!({
                "width": 640, "height": 360, "half_float": true, "output": 0,
                "passes": [{"effect": "Media", "source": 0, "delay": 1}],
                "clips": [
                    {"path": dir.join("media/plate.png"), "width": 16, "height": 9},
                    {"path": elsewhere, "width": 16, "height": 9},
                ],
            }))
            .unwrap()
        };
        let graph = graph_in(&dir);
        let mut project = control_project();
        project.instruments.visual_graph = Some(Box::new(graph.clone()));
        let path = dir.join("song.leviathan.json");
        save(&path, project).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let clips = &json["instruments"]["visual_graph"]["clips"];
        assert_eq!((clips[0]["path"].as_str(), clips[1]["path"].as_str()), (Some("media/plate.png"), elsewhere.to_str()));
        assert_eq!(load(&path).unwrap().instruments.visual_graph.as_deref(), Some(&graph));
        // Moving the folder keeps the media beside the project.
        let moved = dir.with_extension("moved");
        std::fs::rename(&dir, &moved).unwrap();
        let loaded = load(&moved.join("song.leviathan.json")).unwrap();
        assert_eq!(loaded.instruments.visual_graph.as_deref(), Some(&graph_in(&moved)));
        std::fs::remove_dir_all(&moved).unwrap();
    }

    #[test]
    fn visual_graph_round_trip_and_validation() {
        let mut project = control_project();
        let legacy = encode(control_project()).unwrap();
        assert!(!String::from_utf8(legacy.clone()).unwrap().contains("visual_graph"));
        assert!(decode(&legacy).unwrap().instruments.visual_graph.is_none());
        project.instruments.visual_graph = Some(Default::default());
        let bytes = encode(project).unwrap();
        assert_eq!(decode(&bytes).unwrap().instruments.visual_graph, Some(Default::default()));
        let mut bad: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        bad["instruments"]["visual_graph"]["passes"][0]["delay"] = 0.into();
        assert!(decode(&serde_json::to_vec(&bad).unwrap()).is_err());
    }

    #[test]
    fn control_scores_round_trip_with_version_guard_and_preserve_orphan_targets() {
        use leviathan_core::control::{ControlCell, ControlSource};
        let legacy = encode(control_project()).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&legacy).unwrap()["version"], PROJECT_VERSION);
        let mut project = decode(&legacy).unwrap();
        assert_eq!(project.instruments.visual_mode, RunMode::Free);
        assert!(project.patterns[0].controls.is_empty());
        project.instruments.visual_mode = RunMode::Composition;
        let lane = &mut project.patterns[0].controls.lanes[0];
        lane.enabled = true;
        lane.target = ControlTarget::Patch { node: 42, parameter: 0x109 };
        lane.source = ControlSource::Notes(2);
        lane.cells[3] = ControlCell { op: ControlOp::Ramp, value: 0.65, beats: 2.0, ..Default::default() };
        lane.cells[4] = ControlCell {
            op: ControlOp::Lfo, beats: 0.75, shape: leviathan_core::modulation::ModulationShape::Sine,
            centre: 0.5, depth: 0.4, phase: 0.25, ..Default::default()
        };
        lane.cells[6].op = ControlOp::Return;
        let expected = project.patterns[0].controls;
        let bytes = encode(project).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["version"], PROJECT_VERSION);
        let loaded = decode(&bytes).unwrap();
        assert_eq!(loaded.instruments.visual_mode, RunMode::Composition);
        assert_eq!(loaded.patterns[0].controls, expected);
        assert!(loaded.instruments.patch_studio.nodes.is_empty());
        let mut without_visual_clock = loaded;
        without_visual_clock.instruments.visual_mode = RunMode::Free;
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&encode(without_visual_clock).unwrap()).unwrap()["version"], PROJECT_VERSION);
    }

    #[test]
    fn control_validation_rejects_unknown_parameters_bad_values_and_visual_triggers() {
        let mut project = control_project();
        let lane = &mut project.patterns[0].controls.lanes[0];
        lane.enabled = true;
        lane.target = ControlTarget::Visual { parameter: 250 };
        assert!(validate_pattern(&project.patterns[0]).unwrap_err().contains("Unknown"));
        let lane = &mut project.patterns[0].controls.lanes[0];
        lane.target = ControlTarget::Visual { parameter: 1 };
        lane.cells[0].op = ControlOp::Set;
        lane.cells[0].value = 2.0;
        assert!(validate_pattern(&project.patterns[0]).unwrap_err().contains("range"));
        let lane = &mut project.patterns[0].controls.lanes[0];
        lane.cells[0].value = 0.5;
        lane.cells[0].op = ControlOp::Trigger;
        assert!(validate_pattern(&project.patterns[0]).unwrap_err().contains("Trigger"));
        project.patterns[0].controls.lanes[0].cells[0].op = ControlOp::Reset;
        assert!(validate_pattern(&project.patterns[0]).is_ok());
    }

    #[test]
    fn visual_reset_round_trips_with_a_free_visual_clock() {
        let mut project = control_project();
        let lane = &mut project.patterns[0].controls.lanes[0];
        lane.enabled = true;
        lane.target = ControlTarget::Visual { parameter: 0 };
        lane.cells[0].op = ControlOp::Reset;
        let bytes = encode(project).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["version"], PROJECT_VERSION);
        let loaded = decode(&bytes).unwrap();
        assert_eq!(loaded.instruments.visual_mode, RunMode::Free);
        assert_eq!(loaded.patterns[0].controls.lanes[0].cells[0].op, ControlOp::Reset);
    }

    #[test]
    fn project_replaces_saved_file_and_round_trips_patterns_and_embedded_samples() {
        let path =
            std::env::temp_dir().join(format!("leviathan-round-trip-{}.json", std::process::id()));
        let mut patterns: Vec<_> = std::iter::repeat_with(Pattern::default).take(2).collect();
        patterns[0].lanes[1][0].lock.machine = MachineKind::OtisTwin as i16;
        patterns[1].rate = PlaybackRate::Half;
        patterns[1].swing = 0.625;
        patterns[1].lanes[4][63] = NoteCell {
            active: true,
            air: true,
            fill: FillCondition::WhenNoFill,
            probability: 37,
            micro_offset: -9,
            retrig: 3,
            lock: SoundLock {
                machine: 4,
                mask: 0x11,
                values: [0.123_456_79; 8],
            },
            ..NoteCell::default()
        };
        patterns[1].automation[0] = AutomationRow {
            z: 0.75,
            roll: -0.0,
            feedback: 0.42,
            byte_word: 0x98,
            byte_override: false,
        };
        patterns[1].automation[1].byte_override = true;
        let mut chain = PatternChain::default();
        for id in [0, 1, 1] {
            assert!(chain.push(id));
        }
        let pcm = Arc::<[i16]>::from([0, 1000, -2000, 3000]);
        let mut samples = core::array::from_fn(|_| None);
        samples[2] = Some(DecodedWav {
            name: "memory-only.wav".to_string(),
            c4_rate_hz: 22_049.998,
            original_frames: 4,
            original_sr: 22_050,
            peaks: sample_peaks(&pcm),
            samples: Arc::clone(&pcm),
        });
        let mut sample_regions = [SampleRegion::default(); NUM_BANKS];
        sample_regions[0].trim_end = 0.125;
        sample_regions[2] = SampleRegion {
            trim_start: 0.25,
            trim_end: 0.75,
            loop_enabled: true,
        };
        let bender_params = BenderParams {
            shift_norm: 0.16,
            feedback: 0.8,
            decay: 0.7,
            freeze: true,
        };
        let mut lane_patches = default_lane_patches();
        lane_patches[0] = LanePatch::for_machine(MachineKind::OtisTwin);
        let snapshot = |bpm, master_send, selected_pattern, lane_mix| Project {
            bpm,
            master_send,
            delay_mode: DelayMode::LongPingPong,
            bender_params,
            lane_patches,
            lane_mix,
            selected_pattern,
            chain,
            patterns: patterns.clone(),
            samples: samples.clone(),
            sample_regions,
            custom_shader: None,
            voice_calibration: true,
            instruments: Default::default(),
        };
        save(&path, snapshot(120.0, 0.0, 0, LaneMix::default())).unwrap();
        let bpm = f64::from_bits(120.0_f64.to_bits() + 1);
        let send = 0.37_f32;
        let mut mix = LaneMix {
            mute_mask: 0b10,
            solo_mask: 0b1010,
            ..LaneMix::default()
        };
        mix.channels[4].0.level = 1.25;
        mix.channels[4].0.pan = -0.5;
        mix.channels[4].0.delay_send = 0.75;
        mix.channels[4].0.fx_send = 0.61;
        save(&path, snapshot(bpm, send, 1, mix.clone())).unwrap();
        let stored = fs::read_to_string(&path).unwrap();
        assert!(stored.contains(r#""machine":"otis2""#));
        assert!(stored.contains(r#""machine":14"#));
        let project = load(&path).unwrap();
        let mut legacy_json: serde_json::Value = serde_json::from_str(&stored).unwrap();
        legacy_json.as_object_mut().unwrap().remove("voice_calibration");
        fs::write(&path, serde_json::to_vec(&legacy_json).unwrap()).unwrap();
        let legacy = load(&path).unwrap();
        assert!(!legacy.voice_calibration);
        assert_eq!(legacy.lane_patches, lane_patches);
        fs::remove_file(path).unwrap();
        assert_eq!(project.bpm.to_bits(), bpm.to_bits());
        assert_eq!(project.master_send.to_bits(), send.to_bits());
        assert_eq!(project.delay_mode, DelayMode::LongPingPong);
        assert_eq!(project.bender_params, bender_params);
        assert!(project.voice_calibration);
        assert_eq!(project.lane_patches, lane_patches);
        assert_eq!(project.lane_mix, mix);
        assert_eq!(project.sample_regions, sample_regions);
        assert_eq!(project.sample_bank().regions, sample_regions);
        assert_eq!(project.selected_pattern, 1);
        assert_eq!(project.chain, chain);
        assert_eq!(project.patterns[1].automation[1].fixed_byte(), Some(0x00));
        for (original, loaded) in patterns.iter().zip(&project.patterns) {
            assert_eq!(original.rate, loaded.rate);
            assert_eq!(original.swing, loaded.swing);
            assert_eq!(original.lanes, loaded.lanes);
            assert_eq!(original.automation, loaded.automation);
        }
        assert_eq!(
            project.patterns[1].automation[0].roll.to_bits(),
            (-0.0_f32).to_bits()
        );
        let restored = project.samples[2].as_ref().unwrap();
        assert_eq!(restored.samples, pcm);
        assert_eq!(restored.peaks, samples[2].as_ref().unwrap().peaks);
        assert_eq!(
            restored.c4_rate_hz.to_bits(),
            samples[2].as_ref().unwrap().c4_rate_hz.to_bits()
        );
    }

    #[test]
    fn legacy_inverted_trims_reopen_and_invalid_saves_leave_the_file_intact() {
        let path = std::env::temp_dir()
            .join(format!("leviathan-trim-rt-{}.json", std::process::id()));
        let inverted = SampleRegion {
            trim_start: 0.8,
            trim_end: 0.2,
            loop_enabled: true,
        };
        let equal = SampleRegion {
            trim_start: 1.0,
            trim_end: 1.0,
            loop_enabled: false,
        };
        let mut sample_regions = core::array::from_fn(|_| StoredSampleRegion::default());
        sample_regions[0] = StoredSampleRegion(inverted);
        sample_regions[1] = StoredSampleRegion(equal);
        let mut instruments = InstrumentFile::default();
        instruments.routing.region = inverted;
        let legacy = ProjectFile {
            unknown_keys: Default::default(),
            version: PROJECT_VERSION,
            bpm: 120.0,
            master_send: 0.0,
            delay_mode: Default::default(),
            bender_params: Default::default(),
            lane_patches: None,
            lane_mix: LaneMix::default(),
            patterns: vec![Pattern::default()],
            selected_pattern: 0,
            chain: vec![],
            sample_banks: core::array::from_fn(|_| None),
            sample_regions,
            custom_shader: None,
            voice_calibration: false,
            mastering: None,
            instruments: Box::new(instruments),
        };
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let project = load(&path).unwrap();
        let repaired = SampleRegion {
            trim_end: inverted.trim_start,
            ..inverted
        };
        assert_eq!(project.sample_regions[0], repaired);
        assert_eq!(project.sample_regions[1], equal);
        assert_eq!(project.sample_bank().regions[0], repaired);
        assert_eq!(project.instruments.routing.region, repaired);
        for len in [1, 8, 32_768] {
            assert_eq!(repaired.frames(len), inverted.frames(len));
            assert_eq!(repaired.frames(len).len(), 1);
        }

        save(&path, project).unwrap();
        let stored = fs::read(&path).unwrap();
        let encoded: ProjectFile = serde_json::from_slice(&stored).unwrap();
        assert_eq!(encoded.sample_regions[0].0, repaired);
        assert_eq!(encoded.instruments.routing.region, repaired);

        let mut reopened = load(&path).unwrap();
        assert_eq!(reopened.sample_regions[0], repaired);
        reopened.sample_regions[0] = inverted;
        assert_eq!(
            save(&path, reopened).unwrap_err(),
            "Bank B0: invalid sample trim"
        );
        assert_eq!(fs::read(&path).unwrap(), stored);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn legacy_capture_pcm_decodes_at_the_limit_and_rejects_the_next_frame() {
        let prefix = r#"{"rate":48000,"frames":["#;
        let frames = "[100,-200],".repeat(MAX_CAPTURE_FRAMES - 1);
        let valid = format!("{prefix}{frames}[300,-400]]}}");
        let capture: CaptureFile = serde_json::from_str(&valid).unwrap();
        let take = capture.decode().unwrap();
        assert_eq!(take.rate, 48_000);
        assert_eq!(take.frames.len(), MAX_CAPTURE_FRAMES);
        assert_eq!(take.frames[0], [100, -200]);
        assert_eq!(take.frames[MAX_CAPTURE_FRAMES - 1], [300, -400]);
        let oversized = format!("{prefix}{frames}[300,-400],[500,-600]]}}");
        let error = serde_json::from_str::<CaptureFile>(&oversized).err().unwrap();
        assert!(error.to_string().contains("frame budget"));
    }

    #[test]
    fn bbus_settings_keep_old_projects_free_running_and_round_trip() {
        let legacy: InstrumentFile = serde_json::from_str(r#"{"routing":{}}"#).unwrap_or_default();
        assert_eq!(legacy.bbus, BbusSettings::default());
        assert_eq!(BbusSettings::default().grit_lanes(), u8::MAX);
        let mut locked = BbusSettings { cycle_lock: true, ..BbusSettings::default() };
        assert_eq!(locked.grit_lanes(), 0);
        locked.grit[2] = true;
        assert_eq!(locked.grit_lanes(), 0b100);
        let json = serde_json::to_string(&locked).unwrap();
        assert_eq!(serde_json::from_str::<BbusSettings>(&json).unwrap(), locked);
        let file = InstrumentFile { bbus: BbusSettings::default(), ..InstrumentFile::default() };
        assert!(!serde_json::to_string(&file).unwrap().contains("bbus"));
        assert!(!legacy.otis.warm_tables);
        assert_eq!(legacy.oversample.grit_lanes(), u8::MAX);
        let mut oversample = OversampleSettings { enabled: true, ..OversampleSettings::default() };
        assert_eq!(oversample.grit_lanes(), 0);
        oversample.grit[4] = true;
        assert_eq!(oversample.grit_lanes(), 0b1_0000);
        let warm = OtisSettings { warm_tables: true };
        let json = serde_json::to_string(&warm).unwrap();
        assert_eq!(serde_json::from_str::<OtisSettings>(&json).unwrap(), warm);
    }

    #[test]
    fn kit_lane_velocity_curve_round_trips_and_legacy_lanes_stay_on_chip() {
        let legacy: StoredKitLane =
            serde_json::from_str(r#"{"bytebus":false,"clock":1,"drop_samples":true}"#).unwrap();
        assert_eq!(legacy.0.velocity, VelocityCurve::Chip);
        assert!(legacy.0.raw_output);
        assert_eq!(legacy.0.filter_taper, FilterTaper::Squared);
        let fresh = serde_json::to_string(&StoredKitLane(KitLane::default())).unwrap();
        let fresh: StoredKitLane = serde_json::from_str(&fresh).unwrap();
        assert!(!fresh.0.raw_output);
        assert_eq!(fresh.0.filter_taper, FilterTaper::Linear);
        assert_eq!((legacy.0.clock, legacy.0.drop_samples), (1, true));
        let chip = serde_json::to_string(&StoredKitLane(KitLane::default())).unwrap();
        assert!(!chip.contains("velocity"), "{chip}");
        let soft = KitLane { velocity: VelocityCurve::Soft, ..KitLane::default() };
        let json = serde_json::to_string(&StoredKitLane(soft)).unwrap();
        assert!(json.contains(r#""velocity":"Soft""#), "{json}");
        assert_eq!(serde_json::from_str::<StoredKitLane>(&json).unwrap().0, soft);
    }

    #[test]
    fn full_wave8_kit_and_take_share_a_bounded_project_and_reload() {
        use crate::export::{ExportJob, ExportRequest, ExportSettings};
        use leviathan_core::NoteCell;
        use leviathan_core::rack_routing::LaneInput;

        let path = std::env::temp_dir().join(format!("leviathan-wave8-{}.leviathan.json", std::process::id()));
        let mut patterns = vec![Pattern::default(); LEGACY_PATTERN_CAPACITY];
        patterns[0].automation[1].byte_override = true;
        patterns[0].automation[2].byte_word = 0x80;
        let mut instruments = InstrumentSettings {
            take: Take::new(96_000, vec![[i16::MIN, i16::MAX]; MAX_CAPTURE_FRAMES]),
            echo: echo::Params { esp: esp::Mode::Rate128, sync: echo::Sync::ByteBus, echo_mix: 0.4, ..echo::Params::default() },
            ..InstrumentSettings::default()
        };
        for i in 0..CLASSIC_SLOTS {
            instruments.kit.samples[i] = Some(KitSample::new(format!("Drum {i}"), 44_100 + i as u32, vec![2048 - i as i16; MAX_KIT_FRAMES / CLASSIC_SLOTS]).unwrap());
        }
        instruments.kit.params[7].reverse = true;
        instruments.kit.lanes[0].bytebus = true;
        instruments.routing.inputs[4] = LaneInput::Capture;
        let mut patches = default_lane_patches();
        patches[0] = LanePatch::for_machine(MachineKind::OtisKit);
        patterns[0].length = 1;
        for lane in [0, 4] {
            patterns[0].lanes[lane][0] = NoteCell {
                active: true, midi: 60, velocity: 112, ..NoteCell::default()
            };
        }
        let bank_pcm = vec![i16::MIN; MAX_WAVE_LEN];
        let bank = DecodedWav {
            name: "Bank".into(),
            peaks: sample_peaks(&bank_pcm),
            samples: bank_pcm.into(),
            c4_rate_hz: 48_000.0,
            original_frames: MAX_WAVE_LEN,
            original_sr: 48_000,
        };
        let source = Project {
            bpm: 120.0, master_send: 0.0, delay_mode: Default::default(), bender_params: Default::default(),
            lane_mix: LaneMix::default(), lane_patches: patches, patterns, selected_pattern: 0,
            chain: PatternChain::default(), samples: std::array::from_fn(|_| Some(bank.clone())), sample_regions: Default::default(),
            custom_shader: None, voice_calibration: false, instruments: Box::new(instruments),
        };
        save(&path, source).unwrap();
        let bytes_on_disk = fs::metadata(&path).unwrap().len();
        let mut loaded = load(&path).unwrap();
        assert!(bytes_on_disk < MAX_PROJECT_BYTES);
        let take = loaded.instruments.take.as_ref().unwrap();
        assert_eq!(take.frames.len(), MAX_CAPTURE_FRAMES);
        assert!(take.frames.iter().all(|&frame| frame == [i16::MIN, i16::MAX]));
        assert_eq!(loaded.instruments.echo.esp, esp::Mode::Rate128);
        assert_eq!(loaded.patterns[0].automation[1].fixed_byte(), Some(0));
        assert_eq!(loaded.patterns[0].automation[2].fixed_byte(), Some(0x80));
        assert_eq!(loaded.instruments.kit.samples[7].as_ref().unwrap().pcm, vec![2041; MAX_KIT_FRAMES / CLASSIC_SLOTS]);
        assert!(loaded.instruments.kit.params[7].reverse && loaded.instruments.kit.lanes[0].bytebus);
        let old = loaded.instruments.kit.samples[0].as_ref().unwrap().clone();
        let too_big = KitSample::new("Oversized".into(), 48_000, vec![0; old.pcm.len() + 1]).unwrap();
        assert!(loaded.instruments.kit.replace(0, too_big).is_err());
        assert!(Arc::ptr_eq(&old, loaded.instruments.kit.samples[0].as_ref().unwrap()));
        let bounce = path.with_extension("wav");
        ExportJob::start(loaded, false, ExportRequest {
            settings: ExportSettings { tail_seconds: 0.0, ..ExportSettings::default() },
            destination: bounce.clone(),
        }).unwrap().finish().unwrap();
        assert_eq!(fs::metadata(&bounce).unwrap().len(), 44 + 6000 * 4);
        fs::remove_file(&bounce).unwrap();
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn rejects_incompatible_version_invalid_chain_and_wrong_row_count() {
        let mut project = ProjectFile {
            unknown_keys: Default::default(),
            version: PROJECT_VERSION + 1,
            bpm: 120.0,
            master_send: 0.0,
            delay_mode: Default::default(),
            bender_params: Default::default(),
            lane_patches: None,
            lane_mix: LaneMix::default(),
            patterns: vec![Pattern::default()],
            selected_pattern: 0,
            chain: vec![ChainEntryFile::Pattern(1)],
            sample_banks: core::array::from_fn(|_| None),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            mastering: None,
            instruments: Default::default(),
        };
        let mut json = serde_json::to_value(&project).unwrap();
        assert!(project_error(&json).contains("version"));
        project.version = PROJECT_VERSION;
        json = serde_json::to_value(&project).unwrap();
        assert!(project_error(&json).contains("chain"));
        json["patterns"][0]["lanes"][0]
            .as_array_mut()
            .unwrap()
            .pop();
        assert!(project_error(&json).contains("64 rows"));
    }

    #[test]
    fn rejects_out_of_range_sound_lock_machine() {
        let mut pat = Pattern::default();
        pat.lanes[0][0].lock.machine = leviathan_dsp::MACHINE_COUNT as i16;
        let project = ProjectFile {
            unknown_keys: Default::default(),
            version: PROJECT_VERSION,
            bpm: 120.0,
            master_send: 0.0,
            delay_mode: Default::default(),
            bender_params: Default::default(),
            lane_patches: None,
            lane_mix: LaneMix::default(),
            patterns: vec![pat],
            selected_pattern: 0,
            chain: vec![],
            sample_banks: core::array::from_fn(|_| None),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            mastering: None,
            instruments: Default::default(),
        };
        let json = serde_json::to_value(&project).unwrap();
        assert!(project_error(&json).contains("Invalid sound lock"));
    }

    #[test]
    fn expansion_patches_and_step_machine_ids_round_trip() {
        let path =
            std::env::temp_dir().join(format!("leviathan-expansion-{}.json", std::process::id()));
        let engines = [
            MachineKind::CzPhaseDist,
            MachineKind::PolivoksSub,
            MachineKind::ByteBusR2r,
            MachineKind::ElectroPerc,
            MachineKind::WestCoastLpg,
            MachineKind::OtisTranswave,
        ];
        let mut pattern = Pattern::default();
        let mut patches = default_lane_patches();
        for (lane, engine) in engines.into_iter().enumerate() {
            patches[lane] = LanePatch::for_machine(engine);
            patches[lane].params[0] = (lane + 1) as f32 / NUM_LANES as f32;
            pattern.lanes[lane][0].lock.machine = engines[(lane + 1) % engines.len()] as i16;
            pattern.lanes[lane][0].lock.mask = 1 << 3;
            pattern.lanes[lane][0].lock.values[3] = 0.75;
        }
        save(
            &path,
            Project {
                bpm: 120.0,
                master_send: 0.0,
                delay_mode: Default::default(),
                bender_params: Default::default(),
                lane_patches: patches,
                lane_mix: LaneMix::default(),
                patterns: vec![pattern.clone()],
                selected_pattern: 0,
                chain: PatternChain::default(),
                samples: core::array::from_fn(|_| None),
                sample_regions: Default::default(),
                custom_shader: None,
                voice_calibration: false,
                instruments: Default::default(),
            },
        )
        .unwrap();
        let stored = fs::read_to_string(&path).unwrap();
        assert!(stored.contains(r#""machine":"bbus""#));
        let project = load(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(project.lane_patches, patches);
        assert_eq!(project.patterns[0].lanes, pattern.lanes);
    }

    #[test]
    fn cz5000_extensions_round_trip_and_legacy_cz_projects_stay_unlayered() {
        use leviathan_dsp::{cz_env::{CzPreset, CzTonePatch}, mn3209_chorus::ChorusPreset};
        let mut project = control_project();
        project.lane_patches[0] = LanePatch::for_machine(MachineKind::CzPhaseDist);
        project.instruments.cz.chip_lanes = 1;
        project.instruments.cz.tones[0] = Some(CzTonePatch::preset(CzPreset::StepArpWaveSeq).into());
        project.instruments.cz.extensions[0] = crate::cz5000_ui::StoredLane {
            enabled: true, tone_mix: true, macro_depth: 0.625,
            tone_b: Some(CzTonePatch::preset(CzPreset::ElectricPiano8Stage).into()),
            tone_b_detune_cents: 8.5, tone_b_mix: 0.375,
            chorus: crate::cz5000_ui::StoredChorus(ChorusPreset::WarmStringEnsemble.params()),
        };
        let expected = project.instruments.cz;
        let bytes = encode(project).unwrap();
        let restored = decode(&bytes).unwrap();
        assert_eq!(restored.instruments.cz, expected);
        assert_eq!(restored.lane_patches[0].machine, MachineKind::CzPhaseDist);
        let mut legacy: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        legacy["instruments"]["cz"].as_object_mut().unwrap().remove("extensions");
        let old = decode(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert_eq!(old.instruments.cz.chip_lanes, expected.chip_lanes);
        assert_eq!(old.instruments.cz.tones, expected.tones);
        assert!(old.instruments.cz.extensions.iter().all(|lane| *lane == Default::default()));
        let mut invalid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        invalid["instruments"]["cz"]["extensions"][0]["tone_b"]["line"][1]["env"][2]["rate"][7] = 100.into();
        assert!(decode(&serde_json::to_vec(&invalid).unwrap()).is_err());
        let mut invalid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        invalid["instruments"]["cz"]["extensions"][0]["chorus"]["depth"] = 1.1.into();
        assert!(decode(&serde_json::to_vec(&invalid).unwrap()).is_err());
    }

    #[test]
    fn prism_demo_embeds_the_builtin_shader_and_round_trips() {
        let demo = decode(include_bytes!("../../../examples/prism-harp.leviathan.json")).unwrap();
        let restored = decode(&encode(demo).unwrap()).unwrap();
        assert_eq!(restored.lane_patches[0].machine, MachineKind::PrismHarp);
        assert_eq!(restored.patterns[0].lanes[0][7].lock.mask, 1);
        assert_eq!(restored.custom_shader.unwrap().wgsl, include_str!("gpu_view/prism.wgsl"));
    }

    #[test]
    fn shield_demo_embeds_the_builtin_scene_and_is_valid() {
        let demo = decode(include_bytes!("../../../examples/shield.leviathan.json")).unwrap();
        let restored = decode(&encode(demo).unwrap()).unwrap();
        assert_eq!(restored.custom_shader.unwrap().wgsl, crate::gpu_view::SHIELD_WGSL);
        let patch = restored.instruments.patch_studio;
        assert!(patch.is_valid());
        assert!(matches!(patch.to_graph().nodes[0].module, leviathan_dsp::patchbay::PatchModule::BbShield { .. }));
    }

    #[test]
    fn iron_pond_demo_carries_a_changing_byte() {
        let demo = decode(include_bytes!("../../../examples/iron-pond.leviathan.json")).unwrap();
        let bytes: std::collections::BTreeSet<_> = demo.patterns.iter()
            .flat_map(|p| p.automation[..p.length].iter().map(|row| row.fixed_byte().unwrap())).collect();
        assert!(bytes.len() > 12 && bytes.contains(&0) && bytes.contains(&0xFF));
        let listens = decode(include_bytes!("../../../examples/iron-pond-listens.leviathan.json")).unwrap();
        assert!(serde_json::to_string(&listens.instruments.visual_graph).unwrap().contains("heard"));
    }

    #[test]
    fn parametron_demo_loads_three_chained_rings() {
        let demo = decode(include_bytes!("../../../examples/parametron-majority.leviathan.json")).unwrap();
        let graph = demo.instruments.patch_studio.to_graph();
        let rings = graph.nodes[..usize::from(graph.node_count)].iter()
            .filter(|n| matches!(n.module, leviathan_dsp::patchbay::PatchModule::Parametron { .. })).count();
        assert!(rings == 3 && demo.instruments.patch_studio.is_valid());
    }

    #[test]
    fn gendyn_demo_round_trips_lane_and_step_locks() {
        let demo = decode(include_bytes!("../../../examples/gendyn-demo.leviathan.json")).unwrap();
        let restored = decode(&encode(demo).unwrap()).unwrap();
        for lane in 0..3 {
            assert_eq!(restored.lane_patches[lane].machine, MachineKind::Gendyn);
            assert!(restored.patterns[0].lanes[lane].iter().any(|n|
                n.active && n.lock.machine == MachineKind::Gendyn as i16));
        }
        assert_eq!(restored.lane_patches[2].params[5], 1.0);
    }

    #[test]
    fn ion_programs_and_wheels_round_trip_and_bad_programs_are_refused() {
        let mut project = control_project();
        let mut program = leviathan_dsp::ion_lane::init_program();
        program.filters[0].cutoff_hz = 1234.5;
        program.fx2_type = leviathan_dsp::ion::IonFx2Type::PlateReverb;
        program.mod_matrix[3].dst = 11;
        project.instruments.ion.set(2, program);
        let bytes = encode(project).unwrap();
        let restored = decode(&bytes).unwrap();
        let words = |program| leviathan_dsp::ion_lane::program_words(&program);
        assert_eq!(words(restored.instruments.ion.program(2)), words(program));
        assert_eq!(words(restored.instruments.ion.program(0)), words(leviathan_dsp::ion_lane::init_program()));
        let mut bad: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        bad["instruments"]["ion"]["programs"][2][0] = 9.into();
        assert!(decode(&serde_json::to_vec(&bad).unwrap()).is_err());
        let mut project = control_project();
        project.instruments.ion.set_wheels(5, [-0.5, 0.75, 0.0]);
        let restored = decode(&encode(project).unwrap()).unwrap();
        assert_eq!(restored.instruments.ion.wheels(5), [-0.5, 0.75, 0.0]);
    }

    #[test]
    fn esq1_patch_settings_round_trip_and_old_projects_keep_their_defaults() {
        let mut project = control_project();
        project.lane_patches[0] = LanePatch::for_machine(MachineKind::Esq1Hybrid);
        project.lane_patches[1] = LanePatch::for_machine(MachineKind::DigitalWave);
        project.instruments.esq1.patch = leviathan_dsp::esq1::Esq1Preset::ALL[3].patch();
        project.instruments.esq1.macro_depth = 0.625;
        project.instruments.esq1.performance = [0.25, 0.5, 0.75];
        let expected = project.instruments.esq1;
        let bytes = encode(project).unwrap();
        let restored = decode(&bytes).unwrap();
        assert_eq!(restored.instruments.esq1, expected);
        assert_eq!(restored.lane_patches[0].machine, MachineKind::Esq1Hybrid);
        assert_eq!(restored.lane_patches[1].machine, MachineKind::DigitalWave);
        assert_eq!(MachineKind::DigitalWave as u8, 19);
        let mut legacy: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        legacy["instruments"].as_object_mut().unwrap().remove("esq1");
        let old = decode(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(old.instruments.esq1.is_default());
        for (path, value) in [
            (vec!["patch", "filt", "pan"], 16.into()),
            (vec!["macro_depth"], 1.5.into()),
            (vec!["version"], 2.into()),
        ] {
            let mut invalid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let mut target = &mut invalid["instruments"]["esq1"];
            for part in path { target = &mut target[part]; }
            *target = value;
            assert!(decode(&serde_json::to_vec(&invalid).unwrap()).is_err());
        }
    }

    #[test]
    fn droid_memory_settings_and_new_voices_round_trip_without_pcm() {
        use crate::droid_memory_host::{Bank, Mode, Source};
        let path = std::env::temp_dir()
            .join(format!("leviathan-droid-memory-{}.json", std::process::id()));
        let mut project = control_project();
        for (lane, machine) in [(0, MachineKind::DroidGranular), (1, MachineKind::DroidImprint)] {
            project.lane_patches[lane] = LanePatch::for_machine(machine);
            project.lane_patches[lane].params[6] = 0.75;
            project.patterns[0].lanes[lane][0].lock.machine = machine as i16;
        }
        project.instruments.droid_memory.banks[5] = Bank {
            mode: Mode::Overdub, source: Source::PatchAux, retention: 0.73,
        };
        project.instruments.droid_memory.banks[1] = Bank {
            mode: Mode::Record, source: Source::Lane(5), retention: 0.4,
        };
        let expected_memory = project.instruments.droid_memory;
        let expected_patches = project.lane_patches;
        let expected_lanes = project.patterns[0].lanes;
        save(&path, project).unwrap();
        let json = fs::read_to_string(&path).unwrap();
        assert!(json.contains("droid_granular") && json.contains("droid_imprint"));
        assert!(json.contains("droid_memory") && json.contains("patch_aux"));
        assert!(!json.contains("pcm_s16le"));
        let restored = load(&path).unwrap();
        assert_eq!(restored.instruments.droid_memory, expected_memory);
        assert_eq!(restored.lane_patches, expected_patches);
        assert_eq!(restored.patterns[0].lanes, expected_lanes);
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        value["instruments"].as_object_mut().unwrap().remove("droid_memory");
        let old = serde_json::from_value::<ProjectFile>(value.clone()).unwrap().into_project().unwrap();
        assert!(old.instruments.droid_memory.is_default());
        value["instruments"]["droid_memory"] = serde_json::to_value(crate::droid_memory_host::Settings::default()).unwrap();
        value["instruments"]["droid_memory"]["banks"][0]["source"] = serde_json::json!({"lane": 8});
        let error = project_error(&value);
        assert!(error.contains("Droid memory"), "{error}");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn droid_patches_and_numeric_step_locks_round_trip() {
        let path = std::env::temp_dir()
            .join(format!("leviathan-droid-voices-{}.json", std::process::id()));
        let engines = [
            MachineKind::DroidFoldedPhase,
            MachineKind::DroidFm,
            MachineKind::DroidInharmonic,
            MachineKind::DroidPhaseFeedback,
            MachineKind::DroidResonator,
            MachineKind::DroidCoupledPhase,
            MachineKind::DroidNeural,
            MachineKind::DroidRecurrent,
        ];
        let mut patches = default_lane_patches();
        let mut pattern = Pattern::default();
        for (lane, engine) in engines.into_iter().enumerate() {
            patches[lane] = LanePatch::for_machine(engine);
            patches[lane].params[0] = 0.1 + lane as f32 * 0.1;
            patches[lane].params[3] = 0.65;
            pattern.lanes[lane][0].lock.machine = engines[(lane + 1) % engines.len()] as i16;
            pattern.lanes[lane][0].lock.mask = (1 << 1) | (1 << 5);
            pattern.lanes[lane][0].lock.values[1] = 0.91;
            pattern.lanes[lane][0].lock.values[5] = 0.25;
        }
        save(&path, Project {
            bpm: 137.0,
            master_send: 0.0,
            delay_mode: Default::default(),
            bender_params: Default::default(),
            lane_patches: patches,
            lane_mix: LaneMix::default(),
            patterns: vec![pattern.clone()],
            selected_pattern: 0,
            chain: PatternChain::default(),
            samples: core::array::from_fn(|_| None),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            instruments: Default::default(),
        }).unwrap();
        let stored = fs::read_to_string(&path).unwrap();
        for engine in engines {
            assert!(stored.contains(&format!("\"machine\":\"{}\"", engine.spec().slug)));
        }
        let restored = load(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(restored.lane_patches, patches);
        assert_eq!(restored.patterns[0].lanes, pattern.lanes);
    }

    #[test]
    fn older_projects_without_channels_default_to_straight_timing_and_centered_mix() {
        let project = ProjectFile {
            unknown_keys: Default::default(),
            version: 2,
            bpm: 120.0,
            master_send: 0.5,
            delay_mode: Default::default(),
            bender_params: Default::default(),
            lane_patches: None,
            lane_mix: LaneMix {
                mute_mask: 1,
                solo_mask: 2,
                ..LaneMix::default()
            },
            patterns: vec![Pattern::default()],
            selected_pattern: 0,
            chain: vec![],
            sample_banks: core::array::from_fn(|_| None),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            mastering: None,
            instruments: Default::default(),
        };
        let mut json = serde_json::to_value(project).unwrap();
        let fields = json.as_object_mut().unwrap();
        for field in [
            "master_send",
            "delay_mode",
            "bender_params",
            "mute_mask",
            "solo_mask",
            "channels",
            "sample_regions",
        ] {
            assert!(fields.remove(field).is_some());
        }
        json["patterns"][0]["automation"][1]["byte_word"] = serde_json::json!(0x70);
        for row in json["patterns"][0]["automation"].as_array_mut().unwrap() {
            row.as_object_mut().unwrap().remove("byte_override");
        }
        let pattern = json["patterns"][0].as_object_mut().unwrap();
        pattern.remove("swing");
        let lanes = pattern.get_mut("lanes").unwrap().as_array_mut().unwrap();
        lanes.truncate(leviathan_core::LEGACY_NUM_LANES);
        for lane in lanes {
            for cell in lane.as_array_mut().unwrap() {
                let cell = cell.as_object_mut().unwrap();
                cell.remove("micro_offset");
                cell.remove("retrig");
            }
        }
        let old: ProjectFile = serde_json::from_value(json.clone()).unwrap();
        let old = old.into_project().unwrap();
        assert_eq!(old.master_send, 0.0);
        assert_eq!(old.delay_mode, DelayMode::Slapback);
        assert_eq!(old.bender_params, BenderParams::default());
        assert_eq!(old.lane_mix, LaneMix::default());
        assert_eq!(old.sample_regions, [SampleRegion::default(); NUM_BANKS]);
        assert_eq!(old.patterns[0].swing, 0.5);
        assert_eq!(old.patterns[0].lanes[0][0], NoteCell::default());
        assert_eq!(old.patterns[0].automation[0].fixed_byte(), None);
        assert_eq!(old.patterns[0].automation[1].fixed_byte(), Some(0x70));
        json["patterns"][0]["swing"] = serde_json::json!(0.8);
        assert!(project_error(&json).contains("swing"));
        json["patterns"][0]["swing"] = serde_json::json!(0.5);
        json["patterns"][0]["lanes"][0][0]["micro_offset"] = serde_json::json!(-25);
        assert!(project_error(&json).contains("nudge"));
        json["patterns"][0]["lanes"][0][0]["micro_offset"] = serde_json::json!(0);
        json["patterns"][0]["lanes"][0][0]["retrig"] = serde_json::json!(0);
        assert!(project_error(&json).contains("retrigger count"));
        json["patterns"][0]["lanes"][0][0]["retrig"] = serde_json::json!(1);
        json["channels"] = serde_json::to_value(LaneMix::default().channels).unwrap();
        for channel in json["channels"].as_array_mut().unwrap() {
            assert!(channel.as_object_mut().unwrap().remove("fx_send").is_some());
        }
        json["channels"][0]["delay_send"] = serde_json::json!(0.72);
        let pre_bend = serde_json::from_value::<ProjectFile>(json.clone())
            .unwrap()
            .into_project()
            .unwrap();
        assert_eq!(pre_bend.lane_mix.channels[0].0.delay_send, 0.72);
        assert!(pre_bend.lane_mix.dsp_channels().iter().all(|channel| channel.fx_send == 0.0));
        for (field, value) in [("level", 1.251), ("pan", -1.01), ("delay_send", 1.01), ("fx_send", 1.01)] {
            let mut invalid = json.clone();
            invalid["channels"][0][field] = serde_json::json!(value);
            assert!(project_error(&invalid).contains("mixer settings"));
        }
        json["sample_regions"] = serde_json::json!([
            {"trim_start": -0.1, "trim_end": 1.0, "loop_enabled": true},
            {"trim_start": 0.0, "trim_end": 1.0, "loop_enabled": false},
            {"trim_start": 0.0, "trim_end": 1.0, "loop_enabled": false},
            {"trim_start": 0.0, "trim_end": 1.0, "loop_enabled": false}
        ]);
        assert!(project_error(&json).contains("invalid sample trim"));
        json["sample_regions"] = serde_json::json!([
            {"trim_start": 0.8, "trim_end": -0.2, "loop_enabled": false},
            {"trim_start": 0.0, "trim_end": 1.0, "loop_enabled": false},
            {"trim_start": 0.0, "trim_end": 1.0, "loop_enabled": false},
            {"trim_start": 0.0, "trim_end": 1.0, "loop_enabled": false}
        ]);
        assert!(project_error(&json).contains("invalid sample trim"));
        json.as_object_mut().unwrap().remove("sample_regions");
        json["solo_mask"] = serde_json::json!(0x100);
        assert!(project_error(&json).contains("expected u8"));
        json["solo_mask"] = serde_json::json!(0);
        json["bender_params"] = serde_json::json!({
            "shift_norm": 0.5, "decay": 0.4, "feedback": 1.1, "freeze": false
        });
        assert!(project_error(&json).contains("BEND shift, feedback and decay"));
        json.as_object_mut().unwrap().remove("bender_params");
        json["master_send"] = serde_json::json!(1.25);
        assert!(project_error(&json).contains("Master delay send"));
    }

    #[test]
    fn custom_shader_and_lane_mix_round_trip_in_the_same_project() {
        let path = std::env::temp_dir()
            .join(format!("leviathan-shader-rt-{}.json", std::process::id()));
        let patterns = [Pattern::default()];
        let chain = PatternChain::default();
        let samples = core::array::from_fn(|_| None);
        let shader = CustomShader {
            name: "starter_custom.wgsl".to_string(),
            wgsl: leviathan_gpu::STARTER_SHADER_TEMPLATE_WGSL.to_string(),
        };
        let lane_mix = LaneMix {
            mute_mask: 0b10,
            solo_mask: 0b11,
        ..LaneMix::default()
        };

        save(
            &path,
            Project {
                bpm: 120.0,
                master_send: 0.25,
                delay_mode: Default::default(),
                bender_params: Default::default(),
                lane_patches: default_lane_patches(),
                lane_mix: lane_mix.clone(),
                patterns: patterns.to_vec(),
                selected_pattern: 0,
                chain,
                samples,
                sample_regions: Default::default(),
                custom_shader: Some(shader.clone()),
                voice_calibration: false,
                instruments: Default::default(),
            },
        )
        .unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.custom_shader, Some(shader));
        assert_eq!(loaded.lane_mix, lane_mix);

        let raw_bytes = fs::read(&path).unwrap();
        let mut json: serde_json::Value = serde_json::from_slice(&raw_bytes).unwrap();
        json.as_object_mut().unwrap().remove("custom_shader");
        let legacy: ProjectFile = serde_json::from_value(json.clone()).unwrap();
        let legacy = legacy.into_project().unwrap();
        assert_eq!(legacy.custom_shader, None);
        assert_eq!(legacy.lane_mix, lane_mix);

        json["custom_shader"] = serde_json::json!({
            "name": "broken.wgsl",
            "wgsl": "fn fs_main() {"
        });
        assert!(project_error(&json).contains("Unclosed"));

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn optical_reader_settings_round_trip_and_reject_out_of_range() {
        let make = |optical_reader: OpticalReaderSettings| Project {
            bpm: 120.0,
            master_send: 0.0,
            delay_mode: Default::default(),
            bender_params: Default::default(),
            lane_patches: default_lane_patches(),
            lane_mix: LaneMix::default(),
            patterns: vec![Pattern::default()],
            selected_pattern: 0,
            chain: PatternChain::default(),
            samples: core::array::from_fn(|_| None),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            instruments: Box::new(InstrumentSettings {
                optical_reader,
                ..InstrumentSettings::default()
            }),
        };

        let path = std::env::temp_dir().join(format!(
            "leviathan-optical-rt-{}.json",
            std::process::id()
        ));
        save(&path, make(OpticalReaderSettings::default())).unwrap();
        let baseline_json: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(
            baseline_json
                .get("instruments")
                .and_then(|v| v.get("optical_reader"))
                .is_none(),
            "default optical_reader should be omitted from JSON"
        );

        let custom = OpticalReaderSettings {
            enabled: true,
            mode: OpticalReaderMode::Hybrid,
            gain: 0.42,
            scan_hz: 90.0,
            tone_hz: 2_400.0,
            slit_x: 0.35,
            slit_spread: 0.14,
            threshold: 0.55,
        };
        save(&path, make(custom)).unwrap();
        let mut json: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let restored = load(&path).unwrap();
        assert_eq!(restored.instruments.optical_reader, custom);

        json["instruments"]["optical_reader"]["scan_hz"] = serde_json::json!(9999.0);
        assert!(project_error(&json).contains("optical"));

        let mut custom_inserts = [LaneInsert::default(); NUM_LANES];
        custom_inserts[0] = LaneInsert {
            kind: InsertKind::Chorus,
            mix: 0.65,
            rate: 0.35,
            depth: 0.7,
            tone: 0.5,
        };
        custom_inserts[2] = LaneInsert {
            kind: InsertKind::RingMod,
            mix: 0.4,
            rate: 0.25,
            depth: 0.5,
            tone: 0.8,
        };
        let mut with_inserts = make(OpticalReaderSettings::default());
        with_inserts.instruments.lane_inserts = custom_inserts;
        save(&path, with_inserts).unwrap();
        let restored = load(&path).unwrap();
        assert_eq!(restored.instruments.lane_inserts, custom_inserts);

        let mut bad_json: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        bad_json["instruments"]["lane_inserts"][0]["mix"] = serde_json::json!(2.5);
        assert!(project_error(&bad_json).contains("insert"));

        // Performance Morph round-trip, default omission, ControlLane validation & bad input rejection.
        let mut morph = PerformanceMorphSettings::default();
        morph.active_a = 0;
        morph.active_b = 2;
        morph.live_morph = 0.35;
        morph.midi_cc = Some(1);
        morph.snapshots[0].name = "Dry".into();
        morph.snapshots[2].name = "Dub".into();
        morph.snapshots[2].entries.push(MorphEntry {
            target: ControlTarget::Mixer { lane: 0, parameter: leviathan_dsp::control::MIXER_DELAY_SEND },
            value: 0.85,
            depth: 1.0,
        });
        morph.snapshots[2].entries.push(MorphEntry {
            target: ControlTarget::Visual { parameter: 3 },
            value: 0.9,
            depth: 0.75,
        });
        let mut with_morph = make(OpticalReaderSettings::default());
        with_morph.instruments.performance_morph = morph.clone();
        let lane = &mut with_morph.patterns[0].controls.lanes[0];
        lane.enabled = true;
        lane.target = ControlTarget::Performance { parameter: leviathan_dsp::control::PERFORMANCE_MORPH };
        lane.cells[0] = leviathan_core::control::ControlCell {
            op: ControlOp::Set,
            value: 0.0,
            ..Default::default()
        };
        lane.cells[4] = leviathan_core::control::ControlCell {
            op: ControlOp::Ramp,
            value: 1.0,
            ..Default::default()
        };
        save(&path, with_morph).unwrap();
        let restored = load(&path).unwrap();
        assert_eq!(restored.instruments.performance_morph, morph);
        assert_eq!(
            restored.patterns[0].controls.lanes[0].target,
            ControlTarget::Performance { parameter: leviathan_dsp::control::PERFORMANCE_MORPH }
        );

        let mut bad_morph: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        bad_morph["instruments"]["performance_morph"]["live_morph"] = serde_json::json!(1.5);
        assert!(project_error(&bad_morph).contains("morph"));

        // audio_reactive defaults to false (omitted) and round-trips when true.
        let mut with_reactive = make(OpticalReaderSettings::default());
        with_reactive.instruments.audio_reactive = true;
        save(&path, with_reactive).unwrap();
        let restored = load(&path).unwrap();
        assert!(restored.instruments.audio_reactive);

        let _ = fs::remove_file(&path);
    }

    fn project_error(json: &serde_json::Value) -> String {
        let decoded: Result<ProjectFile, _> = serde_json::from_value(json.clone());
        match decoded {
            Ok(file) => file.into_project().err().unwrap(),
            Err(error) => error.to_string(),
        }
    }
}

#[cfg(test)]
mod midi_learn_tests {
    use super::PerformanceMorphSettings;
    use crate::midi::learn::{Mapping, Target};

    #[test]
    fn learned_mappings_round_trip_through_project_settings() {
        let mut settings = PerformanceMorphSettings::default();
        settings.midi_mappings = vec![
            Mapping { channel: 2, controller: 20, target: Target::Morph },
            Mapping { channel: 2, controller: 21, target: Target::SnapshotA },
        ];
        let encoded = serde_json::to_vec(&settings).unwrap();
        let decoded: PerformanceMorphSettings = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded, settings);
        assert!(decoded.is_valid());
    }

    #[test]
    fn invalid_learned_mappings_are_rejected() {
        let mut settings = PerformanceMorphSettings::default();
        settings.midi_mappings = vec![Mapping {
            channel: 16,
            controller: 20,
            target: Target::Morph,
        }];
        assert!(!settings.is_valid());
        settings.midi_mappings = vec![
            Mapping { channel: 0, controller: 20, target: Target::Morph },
            Mapping { channel: 1, controller: 21, target: Target::Morph },
        ];
        assert!(!settings.is_valid());
    }
}
