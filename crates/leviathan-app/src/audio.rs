use std::cell::RefCell;
use std::collections::VecDeque;
use std::env::VarError;
use std::sync::Arc;
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use leviathan_core::morph::{MorphBank, MAX_MORPH_SNAPSHOTS};
use leviathan_core::morph_compiled::{CompiledMorph, MorphInput, MorphLookup};
use leviathan_core::rack_routing::{ByteRoute, RackRouting};
use leviathan_core::control::RunMode;
use leviathan_core::{
    AutomationRow, CvFrame, EngineConfig, LaunchTarget, NoteCell, Pattern, PatternChain,
    SongPlayer, SongStatus, SoundLock, NUM_LANES, ROWS_PER_PATTERN,
};
use leviathan_dsp::{
    lane_dynamics::LaneDynamics,
    lane_fx::LaneInsert,
    optical_reader::{OpticalParams, OpticalReaderSynth, OpticalWaveFrame},
    patchbay::PatchGraph,
    sampler::{SampleBank, SampleRegion, SamplerWindow},
    echo, otis_kit, AudioAnalysis, AudioAnalyzer, BenderParams, DelayMode, LaneChannel, LanePatch,
    LaneSweep, MasterPeaks, SynthRack,
};
use leviathan_gpu::{AudioScopeSnapshot, AudioScopeTap};

use crate::audition;
use crate::capture::{Recorder, Stage, Take, TakeBank, Timing as CaptureTiming};
use crate::kit::{Kit, KitBank, KitSample};
use crate::midi::{MidiEvent, MidiKey, MidiReceiver, MidiTarget, MIDI_QUEUE_CAPACITY};
use crate::midi_output_sequence::MidiOutputSequence;
use crate::project::{
    BbusSettings, ExtendedSampler, NoteGateSettings, OtisSettings, OversampleSettings, Project, PATTERN_BANK_CAPACITY,
};
use crate::shader_bus;

#[cfg(test)]
#[path = "control_audio_tests.rs"]
mod control_audio_tests;

pub enum AudioCommand {
    SetVisualMode(RunMode),
    InstallVisualStream(crate::visual_timeline::VisualProducer),
    InstallProbeStream(crate::live_probes::Producer),
    SetProbeSelection(crate::live_probes::Selection),
    InstallMidiOutput(crate::midi_output::Producer),
    SetPlaying {
        playing: bool,
        request: u64,
    },
    PlayFromRow {
        pattern: usize,
        row: usize,
        request: u64,
    },
    SetFill(bool),
    SetBpm(f64),
    SetMasterSend(f32),
    SetDelayMode(DelayMode),
    SetBenderParams(BenderParams),
    SetEchoParams(echo::Params),
    Audition(Arc<audition::Request>),
    StopAudition,
    SetKit(Arc<Kit>),
    SetKitControls {
        params: [otis_kit::Slot; otis_kit::SLOTS],
        lanes: [otis_kit::Lane; NUM_LANES],
    },
    SetLaneAudibleMask(u8),
    SetLaneChannels([LaneChannel; NUM_LANES]),
    SetConvolution(Option<Arc<crate::convolution::Kernel>>),
    SetMixBuses(leviathan_dsp::buses::Settings),
    SetLaneDynamics { lane: usize, settings: LaneDynamics },
    SetLaneInsert { lane: usize, insert: LaneInsert },
    SetLaneSweeps([Option<LaneSweep>; NUM_LANES]),
    SetMixerEq(leviathan_dsp::eq::MixerEq),
    SetMixerDrive(leviathan_dsp::drive::MixerDrive),
    SetLanePatch { lane: usize, patch: LanePatch },
    SetVoiceCalibration(bool),
    SetNoteGates(NoteGateSettings),
    SetBbus(BbusSettings),
    SetOtis(OtisSettings),
    SetOversample(OversampleSettings),
    SetCz(crate::cz_ui::CzSettings),
    SetOpm(crate::opm_ui::OpmSettings),
    SetEsq1(crate::esq1_ui::Settings),
    SetIonProgram { lane: usize, program: leviathan_dsp::ion::IonProgram },
    SetIonWheels { lane: usize, wheels: [f32; 3] },
    SetJungle(crate::jungle_ui::JungleSettings),
    SetSplice(crate::splice_ui::SpliceSettings),
    SetPerc(crate::perc_ui::PercSettings),
    SetPatchGraph(Arc<PatchGraph>),
    SetDroidMemory(leviathan_dsp::droid_memory_bank::Settings),
    ClearDroidMemory(u8),
    SetRackRouting(RackRouting),
    SetLanWord(Option<u8>),
    SetShaderRoute(shader_bus::Route),
    ShaderReply(shader_bus::LumaReply),
    SetShaderKeying(shader_bus::Keying),
    ClearShaderField,
    SetOpticalReader(OpticalParams),
    OpticalFrame(OpticalWaveFrame),
    SetMorphBank(Arc<MorphBank>),
    SetMorphValue(f32),
    SetMorphPair { a: u8, b: u8 },
    SetMorphMidiCc(Option<u8>),
    SetAudioReactive(bool),
    RecordShaderTake(Arc<shader_bus::Recorder>),
    FinishShaderTake,
    InstallTake(Arc<Take>),
    ArmCapture,
    CancelCapture,
    Reset,

    Launch(LaunchTarget),
    SeekSong { at: leviathan_core::process::Address, carry: bool },
    CueEntry { first: usize, end: Option<usize> },
    ReleaseSection,
    // The UI can be a telemetry block behind a manual launch, stop or chain change.
    ObserverLaunch { from: SongStatus, target: LaunchTarget },
    SetChain(PatternChain),
    SetGestures(Arc<crate::gestures::Bank>),
    SetCell {
        pattern: usize,
        lane: usize,
        row: usize,
        cell: NoteCell,
    },
    PreviewStep {
        lane: usize,
        cell: NoteCell,
    },
    SetAutomation {
        pattern: usize,
        row: usize,
        automation: AutomationRow,
    },
    SetPattern {
        index: usize,
        pattern: Arc<Pattern>,
    },
    ReplaceProject(Arc<AudioProject>),
    SetExtendedSampler(Arc<ExtendedSampler>),
    SetSamplerWindow(SamplerWindow),
    LoadSampleBank {
        bank: usize,
        samples: Arc<[i16]>,
        c4_rate_hz: f32,
    },
    ResetSampleBank {
        bank: usize,
    },
    SetSampleRegion {
        bank: usize,
        region: SampleRegion,
    },
    SetMidiTarget(MidiTarget),
    SetMidiClockFollow(bool),
}

impl AudioCommand {
    pub fn apply_transport(&self, player: &mut SongPlayer, patterns: &[Pattern]) {
        let pattern_count = patterns.len();
        match self {
            Self::SetPlaying { playing, .. } => player.evaluator.playing = *playing,
            Self::PlayFromRow { pattern, row, .. } => {
                player.start_pattern_at_row(patterns, *pattern, *row);
            }
            Self::SetFill(fill) => player.evaluator.fill_active = *fill,
            Self::SetBpm(bpm) => player.evaluator.config.bpm = bpm.clamp(40.0, 240.0),
            Self::SetNoteGates(gates) => player.evaluator.set_retrigger_held_notes(gates.enabled),
            Self::Reset => player.reset_transport(pattern_count),
            Self::Launch(target) => player.launch(*target, pattern_count),
            Self::SeekSong { at, carry } => { player.seek_song(patterns, *at, *carry); }
            Self::CueEntry { first, end } => { player.cue_entry(*first, *end, pattern_count); }
            Self::ReleaseSection => player.release_section(),
            Self::ObserverLaunch { from, target }
                if player.evaluator.playing && from.queued.is_none() && player.status() == *from =>
            {
                player.launch(*target, pattern_count);
            }
            Self::SetChain(chain) => player.set_chain(*chain),
            Self::SetPattern { index, .. } => player.invalidate_pattern_timing(*index),
            Self::ReplaceProject(project) => {
                *player = project.player(player.evaluator.config.sample_rate);
            }
            _ => {}
        }
    }
}

pub struct AudioProject {
    visual_mode: RunMode,
    generation: u64,
    bpm: f64,
    master_send: f32,
    delay_mode: DelayMode,
    bender_params: BenderParams,
    audible_mask: u8,
    lane_channels: [LaneChannel; NUM_LANES],
    impulse: Option<Arc<crate::convolution::Kernel>>,
    mix_buses: leviathan_dsp::buses::Settings,
    lane_dynamics: [LaneDynamics; NUM_LANES],
    lane_patches: [LanePatch; NUM_LANES],
    patterns: Vec<Pattern>,
    selected_pattern: usize,
    chain: PatternChain,
    sample_bank: Box<SampleBank>,
    extended_sampler: Option<Arc<ExtendedSampler>>,
    clips: Option<Arc<crate::clip_lanes::Prepared>>,
    sampler_window: SamplerWindow,
    lane_sweeps: [Option<LaneSweep>; NUM_LANES],
    lane_inserts: [LaneInsert; NUM_LANES],
    mixer_eq: leviathan_dsp::eq::MixerEq,
    mixer_drive: leviathan_dsp::drive::MixerDrive,
    release_spillover: u8,
    voice_calibration: bool,
    note_gates: NoteGateSettings,
    bbus: BbusSettings,
    otis: OtisSettings,
    oversample: OversampleSettings,
    cz: crate::cz_ui::CzSettings,
    opm: crate::opm_ui::OpmSettings,
    esq1: crate::esq1_ui::Settings,
    ion: crate::ion_ui::IonSettings,
    jungle: crate::jungle_ui::JungleSettings,
    splice: crate::splice_ui::SpliceSettings,
    perc: crate::perc_ui::PercSettings,
    patch_graph: PatchGraph,
    droid_memory: leviathan_dsp::droid_memory_bank::Settings,
    routing: RackRouting,
    shader_route: shader_bus::Route,
    shader_keying: shader_bus::Keying,
    optical_reader: OpticalParams,
    gestures: Arc<crate::gestures::Bank>,
    morph_bank: Box<MorphBank>,
    live_morph: f32,
    morph_midi_cc: Option<u8>,
    audio_reactive: bool,
    take: Option<Arc<Take>>,
    kit: Kit,
    echo: echo::Params,
}

impl AudioProject {
    #[cfg(test)]
    pub fn prepare(project: &Project, generation: u64) -> Self {
        Self::prepare_at_rate(project, generation, 48_000)
    }

    pub fn prepare_at_rate(project: &Project, generation: u64, rate: u32) -> Self {
        let mut sample_bank = crate::init_box(SampleBank::init);
        project.load_sample_bank(&mut sample_bank);
        Self {
            generation,
            visual_mode: project.instruments.visual_mode,
            bpm: project.bpm,
            master_send: project.master_send,
            delay_mode: project.delay_mode,
            bender_params: project.bender_params,
            audible_mask: project.lane_mix.audible_mask(),
            lane_channels: project.lane_mix.dsp_channels(),
            impulse: crate::convolution::prepare(project.instruments.impulse.as_deref(), rate),
            mix_buses: project.lane_mix.mix_buses.settings(),
            lane_dynamics: project.lane_mix.lane_dynamics.map(|settings| settings.0),
            lane_patches: project.lane_patches,
            patterns: crate::project::copy_pattern_bank(&project.patterns),
            selected_pattern: project.selected_pattern,
            chain: project.chain,
            sample_bank,
            extended_sampler: project.instruments.extended_sampler.clone(),
            clips: project.instruments.clip_lanes.as_ref()
                .map(|clips| Arc::new(crate::clip_lanes::Prepared::new(clips, rate))),
            sampler_window: project.instruments.sampler_window,
            lane_sweeps: project.instruments.lane_sweeps,
            lane_inserts: project.instruments.lane_inserts,
            mixer_eq: project.instruments.mixer_eq,
            mixer_drive: project.instruments.mixer_drive,
            release_spillover: project.instruments.release_spillover,
            voice_calibration: project.voice_calibration,
            note_gates: project.instruments.note_gates,
            bbus: project.instruments.bbus,
            otis: project.instruments.otis,
            oversample: project.instruments.oversample,
            cz: project.instruments.cz,
            opm: project.instruments.opm,
            esq1: project.instruments.esq1,
            ion: project.instruments.ion.clone(),
            jungle: project.instruments.jungle,
            splice: project.instruments.splice,
            perc: project.instruments.perc,
            patch_graph: project.instruments.patch_studio.to_graph(),
            droid_memory: project.instruments.droid_memory.runtime(),
            routing: project.instruments.routing,
            shader_route: project.instruments.shader_bus.route,
            shader_keying: project.instruments.shader_bus.keying(),
            optical_reader: project.instruments.optical_reader.to_dsp_params(),
            gestures: project.instruments.gestures.clone(),
            morph_bank: Box::new(project.instruments.performance_morph.to_bank()),
            live_morph: project.instruments.performance_morph.live_morph.clamp(0.0, 1.0),
            morph_midi_cc: project.instruments.performance_morph.midi_cc,
            audio_reactive: project.instruments.audio_reactive,
            take: project.instruments.take.clone(),
            kit: project.instruments.kit.clone(),
            echo: project.instruments.echo,
        }
    }

    fn player(&self, sample_rate: f64) -> SongPlayer {
        let count = self.patterns.len().min(PATTERN_BANK_CAPACITY);
        let mut player = SongPlayer::new(EngineConfig {
            bpm: self.bpm,
            sample_rate,
            ..EngineConfig::default()
        });
        player.evaluator.set_retrigger_held_notes(self.note_gates.enabled);
        if let Some(clips) = &self.clips {
            player.evaluator.set_note_event_lanes(clips.mask());
        }
        player.set_chain(self.chain);
        if count > 0 {
            player.launch(
                LaunchTarget::Pattern(self.selected_pattern.min(count - 1)),
                count,
            );
        }
        player
    }
}

enum RetainedSnapshot {
    Impulse(Arc<crate::convolution::Kernel>),
    Pattern(Arc<Pattern>),
    Project(Arc<AudioProject>),
    PatchGraph(Arc<PatchGraph>),
    Sample(Arc<[i16]>),
    ExtendedSampler(Arc<ExtendedSampler>),
    Clips(Arc<crate::clip_lanes::Prepared>),
    Take(Arc<Take>),
    KitSample(Arc<KitSample>),
    Kit(Arc<Kit>),
    Audition(Arc<audition::Request>),
    ShaderTake(Arc<shader_bus::Recorder>),
    Gestures(Arc<crate::gestures::Bank>),
    MorphBank(Arc<MorphBank>),
}

impl RetainedSnapshot {
    fn in_use(&self) -> bool {
        match self {
            Self::Impulse(kernel) => Arc::strong_count(kernel) > 1,
            Self::Pattern(pattern) => Arc::strong_count(pattern) > 1,
            Self::Project(project) => Arc::strong_count(project) > 1,
            Self::PatchGraph(graph) => Arc::strong_count(graph) > 1,
            Self::Sample(sample) => Arc::strong_count(sample) > 1,
            Self::ExtendedSampler(sampler) => Arc::strong_count(sampler) > 1,
            Self::Clips(clips) => Arc::strong_count(clips) > 1,
            Self::Take(take) => Arc::strong_count(take) > 1,
            Self::KitSample(sample) => Arc::strong_count(sample) > 1,
            Self::Kit(kit) => Arc::strong_count(kit) > 1,
            Self::Audition(audition) => Arc::strong_count(audition) > 1,
            Self::ShaderTake(take) => Arc::strong_count(take) > 1,
            Self::Gestures(bank) => Arc::strong_count(bank) > 1,
            Self::MorphBank(bank) => Arc::strong_count(bank) > 1,
        }
    }
}

pub struct AudioControl {
    tx: rtrb::Producer<AudioCommand>,
    pending: VecDeque<AudioCommand>,
    retained: Vec<RetainedSnapshot>,
    visual: Option<crate::visual_timeline::VisualConsumer>,
    probes: Option<crate::live_probes::Consumer>,
    probe_selection: crate::live_probes::Selection,
}

impl AudioControl {
    pub fn new(tx: rtrb::Producer<AudioCommand>) -> Self {
        Self {
            tx,
            pending: VecDeque::new(),
            retained: Vec::new(),
            visual: None,
            probes: None,
            probe_selection: Default::default(),
        }
    }

    /// Allocate the presentation stream on the UI thread once per audio device.
    pub fn enable_visual_stream(&mut self) {
        if self.visual.is_none() {
            let (producer, consumer) = crate::visual_timeline::channel();
            self.visual = Some(consumer);
            self.send(AudioCommand::InstallVisualStream(producer));
        }
    }

    pub fn visual_stream(&mut self) -> Option<&mut crate::visual_timeline::VisualConsumer> { self.visual.as_mut() }

    pub fn update_probes(&mut self, selection: crate::live_probes::Selection) -> Option<crate::live_probes::Snapshot> {
        if selection.is_enabled() && self.probes.is_none() {
            match crate::live_probes::channel() {
                Ok((producer, consumer)) => {
                    self.probes = Some(consumer);
                    self.send(AudioCommand::InstallProbeStream(producer));
                }
                Err(error) => {
                    eprintln!("Live probes unavailable: {error}");
                    return None;
                }
            }
        }
        if selection != self.probe_selection {
            self.probe_selection = selection;
            self.send(AudioCommand::SetProbeSelection(selection));
        }
        let consumer = self.probes.as_mut()?;
        let mut latest = None;
        while let Ok(snapshot) = consumer.pop() { latest = Some(snapshot); }
        latest
    }

    pub fn send(&mut self, command: AudioCommand) {
        if let AudioCommand::ReplaceProject(project) = &command {
            if let Some(clips) = &project.clips {
                if !self.retained.iter().any(|item| {
                    matches!(item, RetainedSnapshot::Clips(held) if Arc::ptr_eq(held, clips))
                }) {
                    self.retained.push(RetainedSnapshot::Clips(Arc::clone(clips)));
                }
            }
        }
        let impulse = match &command {
            AudioCommand::SetConvolution(kernel) => kernel.as_ref(),
            AudioCommand::ReplaceProject(project) => project.impulse.as_ref(),
            _ => None,
        };
        if let Some(kernel) = impulse {
            if !self.retained.iter().any(|item| {
                matches!(item, RetainedSnapshot::Impulse(held) if Arc::ptr_eq(held, kernel))
            }) {
                self.retained.push(RetainedSnapshot::Impulse(Arc::clone(kernel)));
            }
        }
        let take = match &command {
            AudioCommand::InstallTake(take) => Some(take),
            AudioCommand::ReplaceProject(project) => project.take.as_ref(),
            _ => None,
        };
        if let Some(take) = take {
            if !self.retained.iter().any(|item| {
                matches!(item, RetainedSnapshot::Take(retained) if Arc::ptr_eq(retained, take))
            }) {
                self.retained.push(RetainedSnapshot::Take(Arc::clone(take)));
            }
        }
        let extended_sampler = match &command {
            AudioCommand::ReplaceProject(project) => project.extended_sampler.as_ref(),
            AudioCommand::SetExtendedSampler(sampler) => Some(sampler),
            _ => None,
        };
        if let Some(sampler) = extended_sampler {
            if !self.retained.iter().any(|item| {
                matches!(item, RetainedSnapshot::ExtendedSampler(held) if Arc::ptr_eq(held, sampler))
            }) {
                self.retained.push(RetainedSnapshot::ExtendedSampler(Arc::clone(sampler)));
            }
        }
        let kit = match &command {
            AudioCommand::SetKit(kit) => Some(kit.as_ref()),
            AudioCommand::ReplaceProject(project) => Some(&project.kit),
            _ => None,
        };
        if let Some(kit) = kit {
            for sample in kit.samples.iter().flatten() {
                if !self.retained.iter().any(|item| {
                    matches!(item, RetainedSnapshot::KitSample(held) if Arc::ptr_eq(held, sample))
                }) {
                    self.retained.push(RetainedSnapshot::KitSample(Arc::clone(sample)));
                }
            }
        }
        let snapshot = match &command {
            AudioCommand::SetPattern { pattern, .. } => {
                Some(RetainedSnapshot::Pattern(Arc::clone(pattern)))
            }
            AudioCommand::SetKit(kit) => Some(RetainedSnapshot::Kit(Arc::clone(kit))),
            AudioCommand::SetPatchGraph(graph) => Some(RetainedSnapshot::PatchGraph(Arc::clone(graph))),
            AudioCommand::Audition(request) => Some(RetainedSnapshot::Audition(Arc::clone(request))),
            AudioCommand::RecordShaderTake(take) => Some(RetainedSnapshot::ShaderTake(Arc::clone(take))),
            AudioCommand::SetGestures(bank) => Some(RetainedSnapshot::Gestures(bank.clone())),
            AudioCommand::SetMorphBank(bank) => Some(RetainedSnapshot::MorphBank(Arc::clone(bank))),
            AudioCommand::ReplaceProject(project) => {
                Some(RetainedSnapshot::Project(Arc::clone(project)))
            }
            AudioCommand::LoadSampleBank { samples, .. } => {
                Some(RetainedSnapshot::Sample(Arc::clone(samples)))
            }
            _ => None,
        };
        self.retained.extend(snapshot);
        self.pending.push_back(command);
        self.flush();
    }

    pub fn flush(&mut self) {
        if self.tx.is_abandoned() {
            self.pending.clear();
        } else {
            while let Some(command) = self.pending.pop_front() {
                if let Err(rtrb::PushError::Full(command)) = self.tx.push(command) {
                    self.pending.push_front(command);
                    break;
                }
            }
        }
        // After handoff, the UI releases the final reference once the callback is done with it.
        self.retained.retain(RetainedSnapshot::in_use);
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Best-effort non-blocking push for 60 Hz visual-to-audio optical frames.
    /// Drops silently if the RT command ring is full so video frames never delay transport commands.
    pub fn send_optical_frame(&mut self, frame: OpticalWaveFrame) {
        if !self.tx.is_abandoned() {
            let _ = self.tx.push(AudioCommand::OpticalFrame(frame));
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct AudioTelemetry {
    pub render_health: crate::audio_health::AudioRenderHealth,
    pub generation: u64,
    pub cv: CvFrame,
    pub song: SongStatus,
    pub pass: crate::performance_take::Pass,
    pub more_gestures: bool,
    pub master: MasterPeaks,
    pub bus_peaks: leviathan_dsp::buses::Levels,
    pub scope: AudioScopeSnapshot,
    pub playing: bool,
    pub play_request: u64,
    pub capture_stage: Stage,
    pub capture_beats_left: Option<f64>,
    pub capture_timing: Option<CaptureTiming>,
    pub transport_position: (f64, usize),
    pub routed_byte: Option<u8>,
    pub bus_publications: u64,
    pub echo_timing: echo::Timing,
    pub kit_sounding: [u16; NUM_LANES],
    pub clips_sounding: crate::clip_lanes::Sounding,
    /// Tempo of an incoming MIDI clock while it is followed and running.
    pub midi_clock_bpm: Option<f32>,
    pub shader: shader_bus::Status,
    pub patch: leviathan_dsp::patchbay::PatchTelemetry,
    pub(crate) cables: crate::cable_monitor::Report,
    pub droid_memory_seconds: [f32; NUM_LANES],
    pub gesture: Option<crate::gestures::State>,
    pub effective_morph: f32,
    /// Resolved audio-side settings, including score controls and the smoothed morph.
    /// The visual scanner consumes these same settings on its next frame.
    pub optical: OpticalParams,
    pub analysis: AudioAnalysis,
}

#[derive(Clone, Copy)]
struct MidiPreview {
    key: Option<MidiKey>,
    pitch: f32,
    velocity: f32,
    lock: SoundLock,
    retrigger: bool,
}

struct StepPreview {
    lane: usize,
    cell: NoteCell,
    remaining: u32,
    attack: bool,
}

struct RtAudioWorker {
    visual_mode: RunMode,
    visual_stream: Option<crate::visual_timeline::VisualProducer>,
    probe_stream: Option<crate::live_probes::Producer>,
    probe_selection: crate::live_probes::Selection,
    probe_epoch: u64,
    midi_output: Option<MidiOutputSequence>,
    midi_output_audible_mask: u8,
    visual_epoch: u64,
    last_transport_epoch: Option<u64>,
    patterns: Box<[Pattern]>,
    pattern_count: usize,
    player: SongPlayer,
    pass: crate::performance_take::Pass,
    pending_gestures: VecDeque<crate::performance_take::Pass>,
    synth: Box<SynthRack>,
    scope_tap: AudioScopeTap,
    /// Spectrum and triggered trace for `audio_spectra`; buffers sized once in `new`.
    spectrum_tap: crate::spectrum_tap::SpectrumTap,
    cmd_rx: rtrb::Consumer<AudioCommand>,
    tel_tx: rtrb::Producer<AudioTelemetry>,
    tel_divider: u32,
    render_health: crate::audio_health::AudioRenderHealth,
    #[cfg(test)]
    telemetry_snapshots: usize,
    last_reported_gates: [f32; NUM_LANES],
    lan_word: Option<u8>,
    lan_remaining: u32,
    bus_publications: u64,
    bus_clock_high: bool,
    generation: u64,
    play_request: u64,
    midi_events: Option<MidiReceiver>,
    midi_target: MidiTarget,
    midi_preview: [Option<MidiPreview>; NUM_LANES],
    step_preview: Option<StepPreview>,
    takes: TakeBank,
    kit: KitBank,
    extended_sampler: Option<Arc<ExtendedSampler>>,
    clips: Option<Arc<crate::clip_lanes::Prepared>>,
    clip_player: crate::clip_lanes::Player,
    sampler_window: SamplerWindow,
    convolution: crate::convolution::Return,
    echo_storage: Box<[[f32; 2]]>,
    release_tails: RefCell<Box<leviathan_dsp::ReleaseTails>>,
    splice_host: crate::splice_ui::SpliceHost,
    patch_host: crate::patch_host::PatchHostBox,
    cz5000: crate::cz5000_ui::CzLaneHost,
    ion: crate::ion_host::IonLaneHost,
    droid_memory: crate::droid_memory_host::MemoryHost,
    audition: audition::Player,
    recorder: Option<Recorder>,
    last_playing_beat: Option<f64>,
    shader: shader_bus::Clock,
    shader_keying: shader_bus::Keying,
    shader_lookup: ByteRoute,
    optical_reader: OpticalReaderSynth,
    optical_base_params: OpticalParams,
    morph_bank: Box<MorphBank>,
    playing_motion: bool,
    live_pair: [u8; 2],
    gestures: Arc<crate::gestures::Bank>,
    compiled_morph: Box<CompiledMorph>,
    live_morph: f32,
    smooth_morph: f32,
    morph_slew: f32,
    morph_midi_cc: Option<u8>,
    last_effective_morph: f32,
    audio_reactive: bool,
    audio_analyzer: AudioAnalyzer,
    analysis_block: [[f32; 2]; 128],
    analysis_cursor: usize,
    latest_analysis: AudioAnalysis,
    /// Stamped MIDI events waiting for their sample within this block.
    pending_midi: Box<[(u32, MidiEvent)]>,
    pending_len: usize,
    pending_next: usize,
    frame_in_block: u32,
    last_block_at: Option<Instant>,
    sample_clock: u64,
    clock: MidiClock,
}

/// Follows an external MIDI clock: tempo from the tick interval, phase locked
/// to the ticks counted since Start or Continue.
struct MidiClock {
    follow: bool,
    last_tick: Option<u64>,
    interval: Option<f64>,
    ticks: Option<u64>,
    base_beat: f64,
    active_until: u64,
    armed: Option<MidiEvent>,
    bpm: Option<f32>,
}

impl Default for MidiClock {
    fn default() -> Self {
        Self {
            follow: true,
            last_tick: None,
            interval: None,
            ticks: None,
            base_beat: 0.0,
            active_until: 0,
            armed: None,
            bpm: None,
        }
    }
}

impl MidiClock {
    fn active(&self, now: u64) -> bool {
        self.follow && now < self.active_until
    }
}

impl RtAudioWorker {
    fn new(
        initial_pattern: &Pattern,
        sample_rate: f64,
        cmd_rx: rtrb::Consumer<AudioCommand>,
        tel_tx: rtrb::Producer<AudioTelemetry>,
        midi_events: Option<MidiReceiver>,
    ) -> Self {
        let mut patterns = Vec::with_capacity(PATTERN_BANK_CAPACITY);
        for _ in 0..PATTERN_BANK_CAPACITY {
            crate::project::push_blank_pattern(&mut patterns);
        }
        patterns[0].clone_from(initial_pattern);
        Self {
            patterns: patterns.into_boxed_slice(),
            visual_mode: RunMode::Free,
            visual_stream: None,
            probe_stream: None,
            probe_selection: Default::default(),
            probe_epoch: 0,
            midi_output: None,
            midi_output_audible_mask: leviathan_dsp::ALL_LANES_AUDIBLE,
            visual_epoch: 0,
            last_transport_epoch: None,
            pattern_count: 1,
            pass: Default::default(),
            pending_gestures: VecDeque::with_capacity(256),
            player: SongPlayer::new(EngineConfig {
                sample_rate,
                ..EngineConfig::default()
            }),
            // Allocate once during setup, before the worker reaches the callback.
            synth: crate::boxed_rack(sample_rate as f32),
            scope_tap: AudioScopeTap::new(sample_rate as f32),
            spectrum_tap: crate::spectrum_tap::SpectrumTap::new(sample_rate as f32),
            cmd_rx,
            tel_tx,
            tel_divider: 0,
            render_health: Default::default(),
            #[cfg(test)]
            telemetry_snapshots: 0,
            last_reported_gates: [0.0; NUM_LANES],
            lan_word: None,
            lan_remaining: 0,
            bus_publications: 0,
            bus_clock_high: false,
            generation: 0,
            play_request: 0,
            midi_events,
            midi_target: MidiTarget::default(),
            midi_preview: [None; NUM_LANES],
            step_preview: None,
            takes: TakeBank::default(),
            kit: KitBank::default(),
            extended_sampler: None,
            clips: None,
            clip_player: Default::default(),
            sampler_window: SamplerWindow::Off,
            convolution: crate::convolution::Return::new(sample_rate as u32),
            echo_storage: vec![[0.0; 2]; echo::capacity(sample_rate as f32)].into_boxed_slice(),
            release_tails: RefCell::new(crate::init_box(leviathan_dsp::ReleaseTails::init)),
            splice_host: crate::splice_ui::SpliceHost::new(sample_rate as f32),
            patch_host: crate::patch_host::PatchHostBox::new(sample_rate as f32),
            cz5000: crate::cz5000_ui::new_lane_state(sample_rate as f32),
            ion: crate::ion_host::IonLaneHost::new(sample_rate as f32),
            droid_memory: crate::droid_memory_host::MemoryHost::new(sample_rate as f32),
            audition: audition::Player::default(),
            recorder: None,
            last_playing_beat: None,
            shader: shader_bus::Clock::default(),
            shader_keying: shader_bus::Keying::default(),
            shader_lookup: ByteRoute::default(),
            optical_reader: OpticalReaderSynth::new(),
            optical_base_params: OpticalParams::default(),
            morph_bank: Box::new(MorphBank { active_a: 0, active_b: 1, ..Default::default() }),
            playing_motion: false,
            live_pair: [0, 1],
            gestures: Arc::default(),
            compiled_morph: Box::new(CompiledMorph::default()),
            live_morph: 0.0,
            smooth_morph: 0.0,
            morph_slew: crate::gestures::rate(sample_rate as f32),
            morph_midi_cc: None,
            last_effective_morph: 0.0,
            audio_reactive: false,
            audio_analyzer: AudioAnalyzer::default(),
            analysis_block: [[0.0; 2]; 128],
            analysis_cursor: 0,
            latest_analysis: AudioAnalysis::default(),
            pending_midi: vec![(0, MidiEvent::Stop); MIDI_QUEUE_CAPACITY].into_boxed_slice(),
            pending_len: 0,
            pending_next: 0,
            frame_in_block: 0,
            last_block_at: None,
            sample_clock: 0,
            clock: MidiClock::default(),
        }
    }

    /// Drain commands and MIDI before a block of `frames`, called at `now`.
    /// Stamped MIDI events are placed at their offset from the previous
    /// block's start: a constant one-block latency instead of jitter.
    #[cfg(test)]
    fn begin_block(&mut self, frames: usize, now: Instant) {
        self.begin_block_timed(frames, now, Some(now));
    }

    fn begin_block_timed(&mut self, frames: usize, now: Instant, playback_at: Option<Instant>) {
        if let Some(output) = &mut self.midi_output {
            output.begin_block(now, playback_at, self.player.evaluator.config.sample_rate, self.player.evaluator.playing);
        }
        self.drain_commands_inner(Some((frames, now)));
        self.last_block_at = Some(now);
        // A producer installed by this command batch did not exist at entry.
        if let Some(output) = self.midi_output.as_mut().filter(|output| !output.initialized()) {
            output.begin_block(now, playback_at, self.player.evaluator.config.sample_rate, self.player.evaluator.playing);
        }
    }

    #[cfg(test)]
    fn drain_commands(&mut self) {
        self.drain_commands_inner(None);
    }

    fn drain_commands_inner(&mut self, block: Option<(usize, Instant)>) {
        for _ in 0..self.cmd_rx.slots() {
            let Ok(command) = self.cmd_rx.pop() else {
                break;
            };
            // Drop stale external cues before they can interrupt a shader take.
            if let AudioCommand::ObserverLaunch { from, .. } = &command {
                if !self.player.evaluator.playing || from.queued.is_some() || self.player.status() != *from {
                    continue;
                }
            }
            command.apply_transport(&mut self.player, &self.patterns[..self.pattern_count]);
            match command {
                AudioCommand::InstallVisualStream(producer) => self.visual_stream = Some(producer),
                AudioCommand::InstallProbeStream(producer) => self.probe_stream = Some(producer),
                AudioCommand::SetProbeSelection(selection) => {
                    if self.probe_selection.is_enabled() != selection.is_enabled() {
                        self.probe_epoch = self.probe_epoch.wrapping_add(1);
                    }
                    self.probe_selection = selection;
                    self.synth.enable_mix_taps(selection.is_enabled());
                }
                AudioCommand::InstallMidiOutput(producer) => {
                    if let Some(output) = &mut self.midi_output { output.disarm(); }
                    self.midi_output = Some(MidiOutputSequence::new(producer));
                }
                AudioCommand::SetVisualMode(mode) => {
                    if self.visual_mode != mode {
                        self.visual_mode = mode;
                        self.visual_epoch = self.visual_epoch.wrapping_add(1);
                        if mode == RunMode::Composition {
                            self.scope_tap = AudioScopeTap::new(self.player.evaluator.config.sample_rate as f32);
                            self.spectrum_tap.reset(self.player.evaluator.config.sample_rate as f32);
                        }
                    }
                }
                AudioCommand::SetMasterSend(send) => self.synth.set_master_send(send),
                AudioCommand::SetDelayMode(mode) => self.synth.set_delay_mode(mode),
                AudioCommand::SetBenderParams(params) => self.synth.set_bender_params(params),
                AudioCommand::SetEchoParams(params) => self.synth.set_echo_params(params),
                AudioCommand::Audition(request) => self.audition.start(Some(request)),
                AudioCommand::StopAudition => self.audition.start(None),
                AudioCommand::SetBpm(bpm) => self.synth.set_tempo(bpm),
                AudioCommand::SetKit(kit) => {
                    self.synth.set_kit_controls(kit.params, kit.lanes);
                    self.kit.install(&kit, self.synth.kit_generations());
                }
                AudioCommand::SetKitControls { params, lanes } => {
                    self.synth.set_kit_controls(params, lanes);
                }
                AudioCommand::SetLaneAudibleMask(mask) => {
                    self.midi_output_audible_mask = mask;
                    self.synth.set_lane_audible_mask(mask);
                }
                AudioCommand::SetLaneChannels(channels) => self.synth.set_lane_channels(channels),
                AudioCommand::SetConvolution(kernel) => {
                    self.convolution.install(kernel);
                    self.synth.clear_convolution_return();
                }
                AudioCommand::SetMixBuses(settings) => self.synth.set_mix_buses(settings),
                AudioCommand::SetLaneDynamics { lane, settings } => self.synth.set_lane_dynamics(lane, settings),
                AudioCommand::SetMixerEq(eq) => self.synth.set_mixer_eq(eq),
                AudioCommand::SetMixerDrive(drive) => self.synth.set_mixer_drive(drive),
                AudioCommand::SetLaneSweeps(sweeps) => self.synth.set_lane_sweeps(sweeps),
                AudioCommand::SetLaneInsert { lane, insert } => {
                    self.synth.set_lane_insert(lane, insert);
                }
                AudioCommand::SetLanePatch { lane, patch } => self.synth.set_lane_patch(lane, patch),
                AudioCommand::SetVoiceCalibration(enabled) => {
                    self.synth.set_voice_calibration(enabled);
                }
                AudioCommand::SetNoteGates(gates) => {
                    self.synth.set_note_release_lanes(gates.release_lanes());
                }
                AudioCommand::SetBbus(bbus) => self.synth.set_bbus_grit_lanes(bbus.grit_lanes()),
                AudioCommand::SetOtis(otis) => self.synth.set_otis_warm_tables(otis.warm_tables),
                AudioCommand::SetOversample(o) => self.synth.set_alias_grit_lanes(o.grit_lanes()),
                AudioCommand::SetCz(settings) => {
                    settings.apply(&mut self.synth);
                    settings.apply_extensions(&self.cz5000);
                }
                AudioCommand::SetOpm(settings) => settings.apply(&mut self.synth),
                AudioCommand::SetEsq1(settings) => settings.apply(&mut self.synth),
                AudioCommand::SetIonProgram { lane, program } => self.ion.set_program(lane, &program),
                AudioCommand::SetIonWheels { lane, wheels } => self.ion.set_wheels(lane, wheels),
                AudioCommand::SetJungle(settings) => settings.apply(&mut self.synth),
                AudioCommand::SetSplice(settings) => settings.apply(&mut self.synth),
                AudioCommand::SetPerc(settings) => settings.apply(&mut self.synth),
                AudioCommand::SetPatchGraph(graph) => { let _ = self.patch_host.set_graph(&graph); }
                AudioCommand::SetDroidMemory(settings) => self.droid_memory.set_settings(settings),
                AudioCommand::ClearDroidMemory(bank) => self.droid_memory.clear(bank),
                AudioCommand::SetLanWord(word) => {
                    self.lan_word = word;
                    self.lan_remaining = if word.is_some() { (self.player.evaluator.config.sample_rate * 0.75) as u32 } else { 0 };
                }
                AudioCommand::SetRackRouting(routing) => {
                    if self.synth.set_routing(routing) {
                        self.shader_lookup = routing.bytebus;
                    }
                }
                AudioCommand::SetShaderRoute(route) => {
                    self.shader.set_route(route);
                    self.tel_divider = 255;
                }
                AudioCommand::SetShaderKeying(keying) => {
                    self.shader_keying = keying;
                    self.shader.set_keying(keying);
                }
                AudioCommand::ShaderReply(reply) => self.shader.reply(reply),
                AudioCommand::ClearShaderField => {
                    self.shader.clear_field();
                    self.optical_reader.reset();
                    self.tel_divider = 255;
                }
                AudioCommand::SetOpticalReader(params) => {
                    self.optical_base_params = params;
                    self.optical_reader.set_params(params);
                }
                AudioCommand::OpticalFrame(frame) => {
                    self.optical_reader.push_frame(frame);
                }
                AudioCommand::SetGestures(bank) => self.gestures = bank,
                AudioCommand::SetMorphBank(bank) => {
                    self.live_pair = [bank.active_a, bank.active_b];
                    *self.morph_bank = *bank;
                    self.compiled_morph.rebuild(&self.morph_bank);
                    self.tel_divider = 255;
                }
                AudioCommand::SetMorphValue(value) => {
                    if value.is_finite() {
                        self.live_morph = value.clamp(0.0, 1.0);
                        self.tel_divider = 255;
                    }
                }
                AudioCommand::SetMorphPair { a, b } => {
                    let max_idx = (MAX_MORPH_SNAPSHOTS - 1) as u8;
                    self.morph_bank.active_a = a.min(max_idx);
                    self.morph_bank.active_b = b.min(max_idx);
                    self.live_pair = [a.min(max_idx), b.min(max_idx)];
                    self.compiled_morph.rebuild(&self.morph_bank);
                    self.tel_divider = 255;
                }
                AudioCommand::SetMorphMidiCc(cc) => {
                    self.morph_midi_cc = cc.filter(|&c| c <= 127);
                }
                AudioCommand::SetAudioReactive(enabled) => {
                    self.audio_reactive = enabled;
                    if !enabled {
                        self.audio_analyzer.reset();
                        self.analysis_cursor = 0;
                        self.latest_analysis = AudioAnalysis::default();
                    }
                    self.tel_divider = 255;
                }
                AudioCommand::RecordShaderTake(take) => self.shader.record(take),
                AudioCommand::SeekSong { .. } => {
                    if let Some(output) = &mut self.midi_output { output.discontinuity(); }
                    self.cancel_capture();
                    self.last_playing_beat = None;
                    self.synth.reset_transport_clocks();
                    self.shader.reset_transport();
                    self.tel_divider = 255;
                }
                AudioCommand::ReleaseSection => {}
                AudioCommand::FinishShaderTake
                | AudioCommand::CueEntry { .. }
                | AudioCommand::Launch(_)
                | AudioCommand::ObserverLaunch { .. }
                | AudioCommand::SetChain(_) => {
                    self.shader.finish_recording();
                }
                AudioCommand::InstallTake(take) => {
                    self.takes
                        .install(Some(take), self.synth.capture_generations());
                }
                AudioCommand::ArmCapture => {
                    if let Some(recorder) = &mut self.recorder {
                        recorder.arm(self.generation);
                    }
                }
                AudioCommand::Reset => {
                    self.probe_epoch = self.probe_epoch.wrapping_add(1);
                    if let Some(output) = &mut self.midi_output { output.discontinuity(); }
                    self.cancel_capture();
                    self.last_playing_beat = None;
                    self.synth.reset_transport_clocks();
                    self.patch_host.reset_transport();
                    self.cz5000.borrow_mut().reset();
                    self.ion.reset();
                    self.shader.reset_transport();
                    self.tel_divider = 255;
                }
                AudioCommand::CancelCapture => self.cancel_capture(),
                AudioCommand::SetCell {
                    pattern,
                    lane,
                    row,
                    cell,
                } => {
                    if pattern < self.pattern_count && lane < NUM_LANES && row < ROWS_PER_PATTERN {
                        self.patterns[pattern].lanes[lane][row] = cell;
                    }
                }
                AudioCommand::PreviewStep { lane, cell } => {
                    if !self.player.evaluator.playing
                        && lane < NUM_LANES
                        && cell.active
                        && !cell.air
                    {
                        self.step_preview = Some(StepPreview {
                            lane,
                            cell,
                            remaining: (0.14 * self.player.evaluator.config.sample_rate)
                                .max(1.0) as u32,
                            attack: true,
                        });
                    }
                }
                AudioCommand::SetAutomation {
                    pattern,
                    row,
                    automation,
                } => {
                    if pattern < self.pattern_count && row < ROWS_PER_PATTERN {
                        self.patterns[pattern].automation[row] = automation;
                    }
                }
                AudioCommand::SetPattern { index, pattern } => {
                    if index <= self.pattern_count && index < self.patterns.len() {
                        self.patterns[index].clone_from(&pattern);
                        self.pattern_count = self.pattern_count.max(index + 1);
                    }
                }
                AudioCommand::ReplaceProject(project) => {
                    self.probe_epoch = self.probe_epoch.wrapping_add(1);
                    if let Some(output) = &mut self.midi_output { output.disarm(); }
                    self.visual_mode = project.visual_mode;
                    self.visual_epoch = self.visual_epoch.wrapping_add(1);
                    self.last_transport_epoch = None;
                    self.audition.start(None);
                    for (dest, source) in self.patterns.iter_mut().zip(&project.patterns) {
                        dest.clone_from(source);
                    }
                    self.pattern_count = project.patterns.len().min(self.patterns.len());
                    self.synth.sample_bank.copy_from(&project.sample_bank);
                    self.extended_sampler.clone_from(&project.extended_sampler);
                    self.clips.clone_from(&project.clips);
                    self.clip_player = Default::default();
                    self.sampler_window = project.sampler_window;
                    self.synth.set_lane_audible_mask(project.audible_mask);
                    self.midi_output_audible_mask = project.audible_mask;
                    self.synth.set_lane_channels(project.lane_channels);
                    self.convolution.install(project.impulse.clone());
                    self.synth.set_mix_buses(project.mix_buses);
                    self.synth.set_all_lane_dynamics(project.lane_dynamics);
                    self.synth.set_lane_patches(project.lane_patches);
                    self.synth.set_voice_calibration(project.voice_calibration);
                    self.synth.set_note_release_lanes(project.note_gates.release_lanes());
                    self.synth.set_lane_sweeps(project.lane_sweeps);
                    self.synth.set_lane_inserts(project.lane_inserts);
                    self.synth.set_mixer_eq(project.mixer_eq);
                    self.synth.set_mixer_drive(project.mixer_drive);
                    self.synth.set_release_spillover(project.release_spillover);
                    self.synth.set_bbus_grit_lanes(project.bbus.grit_lanes());
                    self.synth.set_otis_warm_tables(project.otis.warm_tables);
                    self.synth.set_alias_grit_lanes(project.oversample.grit_lanes());
                    project.cz.apply(&mut self.synth);
                    self.cz5000.borrow_mut().reset();
                    self.ion.reset();
                    project.ion.apply(&self.ion);
                    project.cz.apply_extensions(&self.cz5000);
                    project.opm.apply(&mut self.synth);
                    project.esq1.apply(&mut self.synth);
                    project.jungle.apply(&mut self.synth);
                    project.splice.apply(&mut self.synth);
                    project.perc.apply(&mut self.synth);
                    self.patch_host.reset_transport();
                    let _ = self.patch_host.set_graph(&project.patch_graph);
                    self.droid_memory.clear_all();
                    self.droid_memory.set_settings(project.droid_memory);
                    self.synth.set_routing(project.routing);
                    self.shader.reset_transport();
                    self.shader.set_route(project.shader_route);
                    self.shader_keying = project.shader_keying;
                    self.shader.set_keying(project.shader_keying);
                    self.shader_lookup = project.routing.bytebus;
                    self.optical_reader.reset();
                    self.optical_base_params = project.optical_reader;
                    self.optical_reader.set_params(project.optical_reader);
                    self.gestures = project.gestures.clone();
                    self.live_pair = [project.morph_bank.active_a, project.morph_bank.active_b];
                    *self.morph_bank = *project.morph_bank;
                    self.compiled_morph.rebuild(&self.morph_bank);
                    self.live_morph = project.live_morph.clamp(0.0, 1.0);
                    self.smooth_morph = self.live_morph;
                    self.last_effective_morph = self.live_morph;
                    self.morph_midi_cc = project.morph_midi_cc;
                    self.audio_reactive = project.audio_reactive;
                    self.audio_analyzer.reset();
                    self.analysis_cursor = 0;
                    self.latest_analysis = AudioAnalysis::default();
                    self.synth.reset_voices();
                    self.synth.reset_byte_route();
                    self.takes
                        .install(project.take.clone(), self.synth.capture_generations());
                    self.cancel_capture();
                    self.last_playing_beat = None;
                    self.synth.set_delay_mode(project.delay_mode);
                    self.synth.set_kit_controls(project.kit.params, project.kit.lanes);
                    self.kit.install(&project.kit, self.synth.kit_generations());
                    self.synth.set_bender_params(project.bender_params);
                    self.synth.set_echo_params(project.echo);
                    self.synth.set_tempo(project.bpm);
                    self.synth.reset_master(project.master_send);
                    self.generation = project.generation;
                    self.pass = Default::default();
                    self.playing_motion = false;
                    self.pending_gestures.clear();
                    self.tel_divider = 255;
                    // Match the project-open cursor before the next MIDI batch.
                    self.midi_target = MidiTarget {
                        pattern: self.player.status().pattern,
                        ..MidiTarget::default()
                    };
                    self.midi_preview = [None; NUM_LANES];
                    if let Some(events) = &mut self.midi_events {
                        events.discard_pending();
                    }
                }
                AudioCommand::LoadSampleBank {
                    bank,
                    samples,
                    c4_rate_hz,
                } => {
                    self.synth
                        .sample_bank
                        .load_pcm_with_rate(bank, &samples, c4_rate_hz);
                }
                AudioCommand::SetExtendedSampler(sampler) => {
                    self.extended_sampler = Some(sampler);
                    self.synth.retrigger_gates();
                }
                AudioCommand::SetSamplerWindow(mode) => {
                    self.sampler_window = mode;
                    self.synth.retrigger_gates();
                }
                AudioCommand::ResetSampleBank { bank } => {
                    self.synth.sample_bank.reset_rom_bank(bank)
                }
                AudioCommand::SetSampleRegion { bank, region } => {
                    self.synth.sample_bank.set_region(bank, region);
                }
                AudioCommand::SetPlaying { request, playing } => {
                    self.play_request = request;
                    self.tel_divider = 255;
                    if !playing {
                        self.cancel_capture();
                        self.last_playing_beat = None;
                        self.shader.finish_recording();
                    }
                }
                AudioCommand::PlayFromRow {
                    pattern, request, ..
                } if pattern < self.pattern_count => {
                    if let Some(output) = &mut self.midi_output { output.discontinuity(); }
                    self.play_request = request;
                    self.cancel_capture();
                    self.last_playing_beat = None;
                    self.synth.reset_transport_clocks();
                    self.patch_host.reset_transport();
                    self.cz5000.borrow_mut().reset();
                    self.ion.reset();
                    self.shader.reset_transport();
                    self.tel_divider = 255;
                }
                AudioCommand::SetMidiTarget(target) => self.midi_target = target,
                AudioCommand::SetMidiClockFollow(follow) => {
                    self.clock.follow = follow;
                    if !follow {
                        self.clock = MidiClock { follow, ..MidiClock::default() };
                    }
                }
                _ => {}
            }
        }
        self.drain_midi(block);
        self.takes.release_unused(self.synth.capture_generations());
        self.kit.release_unused(self.synth.kit_generations());
        if let Some(recorder) = &mut self.recorder {
            recorder.flush();
        }
    }

    fn cancel_capture(&mut self) {
        if let Some(recorder) = &mut self.recorder {
            recorder.cancel();
        }
    }

    fn drain_midi(&mut self, block: Option<(usize, Instant)>) {
        let Some(events) = &mut self.midi_events else {
            return;
        };
        let (release, count) = events.begin_batch();
        if release {
            self.release_midi(None);
        }
        // Events left from the last block (none in normal running) play now.
        while self.pending_next < self.pending_len {
            let event = self.pending_midi[self.pending_next].1;
            self.pending_next += 1;
            self.handle_midi(event);
        }
        self.pending_len = 0;
        self.pending_next = 0;
        self.frame_in_block = 0;
        let rate = self.player.evaluator.config.sample_rate;
        for _ in 0..count {
            let Some((event, at)) = self.midi_events.as_mut().and_then(MidiReceiver::pop_timed)
            else {
                continue;
            };
            let offset = match (block, at, self.last_block_at) {
                (Some((frames, _)), Some(at), Some(previous)) if frames > 0 => {
                    let seconds = at.saturating_duration_since(previous).as_secs_f64();
                    ((seconds * rate).round() as usize).min(frames - 1) as u32
                }
                _ => 0,
            };
            if offset == 0 || self.pending_len == self.pending_midi.len() {
                self.handle_midi(event);
            } else {
                self.pending_midi[self.pending_len] = (offset, event);
                self.pending_len += 1;
            }
        }
    }

    /// Apply events whose sample in this block has come.
    #[inline]
    fn apply_due_midi(&mut self) {
        while self.pending_next < self.pending_len
            && self.pending_midi[self.pending_next].0 <= self.frame_in_block
        {
            let event = self.pending_midi[self.pending_next].1;
            self.pending_next += 1;
            self.handle_midi(event);
        }
        self.frame_in_block = self.frame_in_block.saturating_add(1);
    }

    fn handle_midi(&mut self, event: MidiEvent) {
        if matches!(event, MidiEvent::Clock | MidiEvent::Start | MidiEvent::Continue | MidiEvent::Stop)
            && self.midi_output.as_ref().is_some_and(MidiOutputSequence::clock_master)
        {
            // Clock output makes Leviathan the master. Check the shared arm
            // state here too: it can change between block entry and an input
            // event. An earlier armed input Start must not fire after disarm.
            self.clock.armed = None;
            self.clock.ticks = None;
            self.clock.active_until = 0;
            self.clock.bpm = None;
            return;
        }
        {
            match Some(event) {
                Some(MidiEvent::NoteOn { key, velocity }) => {
                    self.release_midi(Some(key));
                    let target = self.midi_target;
                    if target.pattern < self.pattern_count
                        && target.lane < NUM_LANES
                        && target.row < ROWS_PER_PATTERN
                    {
                        let cell = self.patterns[target.pattern].lanes[target.lane][target.row];
                        let config = &self.player.evaluator.config;
                        let semitones = i32::from(key.note) + config.key_offset - config.pitch_zero;
                        self.midi_preview[target.lane] = Some(MidiPreview {
                            key: Some(key),
                            pitch: semitones as f32 / 12.0,
                            velocity: f32::from(velocity) / 127.0 * config.v_high,
                            lock: cell.lock,
                            retrigger: true,
                        });
                    }
                }
                Some(MidiEvent::NoteOff(key)) => self.release_midi(Some(key)),
                Some(MidiEvent::ControlChange { controller, value, .. }) => {
                    if self.morph_midi_cc == Some(controller) {
                        self.live_morph = (f32::from(value) / 127.0).clamp(0.0, 1.0);
                        self.tel_divider = 255;
                    }
                }
                Some(MidiEvent::Clock) => self.on_clock(),
                Some(event @ (MidiEvent::Start | MidiEvent::Continue))
                    if self.clock.active(self.sample_clock) =>
                {
                    // Start on the next tick, which marks the downbeat.
                    if event == MidiEvent::Start {
                        self.player.evaluator.playing = false;
                    }
                    self.clock.armed = Some(event);
                }
                Some(event) => {
                    if event == MidiEvent::Stop {
                        self.clock.armed = None;
                        self.clock.ticks = None;
                    }
                    if event.apply_transport(&mut self.player, self.pattern_count) {
                        if matches!(event, MidiEvent::Start | MidiEvent::Stop) {
                            self.cancel_capture();
                            self.last_playing_beat = None;
                            self.shader.finish_recording();
                        }
                        if event == MidiEvent::Start {
                            self.synth.reset_transport_clocks();
                            self.patch_host.reset_transport();
                            self.cz5000.borrow_mut().reset();
                            self.ion.reset();
                            self.shader.reset_transport();
                        }
                        self.tel_divider = 255;
                    }
                }
                None => {}
            }
        }
    }

    fn on_clock(&mut self) {
        let now = self.sample_clock;
        let rate = self.player.evaluator.config.sample_rate;
        if let Some(last) = self.clock.last_tick {
            let dt = now.saturating_sub(last) as f64;
            // 24 ticks per beat between 20 and 400 bpm; anything else restarts the estimate.
            let bpm = 60.0 * rate / (24.0 * dt.max(1.0));
            if (20.0..=400.0).contains(&bpm) {
                let interval = self.clock.interval.map_or(dt, |i| i + 0.1 * (dt - i));
                self.clock.interval = Some(interval);
            } else {
                self.clock.interval = None;
            }
        }
        self.clock.last_tick = Some(now);
        self.clock.active_until = now + (0.5 * rate) as u64;
        if !self.clock.follow {
            return;
        }
        if let Some(armed) = self.clock.armed.take() {
            let start = armed == MidiEvent::Start;
            if start {
                armed.apply_transport(&mut self.player, self.pattern_count);
                self.cancel_capture();
                self.last_playing_beat = None;
                self.synth.reset_transport_clocks();
                self.patch_host.reset_transport();
                self.cz5000.borrow_mut().reset();
                self.ion.reset();
                self.shader.reset_transport();
            } else {
                self.player.evaluator.playing = true;
            }
            self.clock.base_beat = self.player.cursor_position(&self.patterns[..self.pattern_count]).0;
            self.clock.ticks = Some(0);
            self.tel_divider = 255;
        } else if let Some(ticks) = &mut self.clock.ticks {
            if self.player.evaluator.playing {
                *ticks += 1;
            }
        }
        let Some(interval) = self.clock.interval else { return };
        let tempo = 60.0 * rate / (24.0 * interval);
        self.clock.bpm = Some(tempo as f32);
        let mut bpm = tempo;
        if let (true, Some(ticks)) = (self.player.evaluator.playing, self.clock.ticks) {
            // Pull the transport toward the tick count: half the phase
            // error per beat, at most 5 % of the tempo.
            let expected = self.clock.base_beat + ticks as f64 / 24.0;
            let actual = self.player.cursor_position(&self.patterns[..self.pattern_count]).0;
            bpm *= 1.0 + (0.5 * (expected - actual)).clamp(-0.05, 0.05);
        }
        let bpm = bpm.clamp(40.0, 240.0);
        self.player.evaluator.config.bpm = bpm;
        self.synth.set_tempo(bpm);
    }

    fn release_midi(&mut self, key: Option<MidiKey>) {
        for preview in self.midi_preview.iter_mut().flatten() {
            if key.is_none() || preview.key == key {
                preview.key = None;
            }
        }
    }

    fn midi_frame(&mut self, mut cv: CvFrame, retrigger: bool) -> CvFrame {
        let mut lanes = if retrigger { u8::MAX } else { 0 };
        for (lane, slot) in self.midi_preview.iter_mut().enumerate() {
            let Some(preview) = slot else { continue };
            let bit = 1 << lane;
            let held = preview.key.is_some();
            let attack = std::mem::take(&mut preview.retrigger);
            if !held && !attack && cv.gate_v[lane] > 2.5 {
                *slot = None;
                lanes |= bit;
                continue;
            }
            // A held note keeps its own gate and attack through sequence launches.
            // After release, preserve its tail until the next sequenced gate.
            lanes &= !bit;
            cv.retrigger_mask &= !bit;
            if attack {
                lanes |= bit;
            }
            cv.pitch_v[lane] = preview.pitch;
            cv.velocity_v[lane] = preview.velocity;
            cv.locks[lane] = preview.lock;
            cv.mixer_locks[lane] = Default::default();
            cv.gate_v[lane] = if held || attack {
                self.player.evaluator.config.v_high
            } else {
                0.0
            };
        }
        if lanes != 0 {
            self.synth.retrigger_lanes(lanes);
        }
        cv
    }

    fn preview_step_frame(&mut self, mut frame: CvFrame) -> CvFrame {
        let Some(preview) = &mut self.step_preview else { return frame };
        if self.player.evaluator.playing
            || preview.remaining == 0
            || self.midi_preview[preview.lane].is_some()
        {
            self.step_preview = None;
            return frame;
        }
        preview.remaining -= 1;
        let lane = preview.lane;
        let config = &self.player.evaluator.config;
        let semitones = i32::from(preview.cell.midi) + config.key_offset - config.pitch_zero;
        frame.pitch_v[lane] = semitones as f32 / 12.0;
        frame.velocity_v[lane] = f32::from(preview.cell.velocity.min(127)) / 127.0 * config.v_high;
        frame.locks[lane] = preview.cell.lock;
