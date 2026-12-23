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
    pub instruments: InstrumentSettings,
}

#[derive(Clone, Default)]
pub struct InstrumentSettings {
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
            instruments: InstrumentSettings {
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
            },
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
