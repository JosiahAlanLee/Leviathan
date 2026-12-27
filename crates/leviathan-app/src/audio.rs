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
    InstallPlugin { node: u16, stage: Box<leviathan_plugins::Stage> },
    RemovePlugin(u16),
    SetDroidMemory(leviathan_dsp::droid_memory_bank::Settings),
    ClearDroidMemory(u8),
    SetRackRouting(RackRouting),
    SetLanWord(Option<u8>),
    /// The UI thread keeps its own reference, so dropping this one never frees it.
    SetRackLink(Option<Arc<crate::rack_link::Shared>>),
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
    pub muse_lights:u64,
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
    #[cfg(target_os="linux")] sc: Option<crate::sc_lane::Lane>,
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
    rack_link: crate::rack_link::Port,
    /// Lanes that restarted a note on this sample, from the score or played live.
    restarts: u8,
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
            #[cfg(target_os="linux")] sc: None,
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
            rack_link: Default::default(),
            restarts: 0,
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
        #[cfg(target_os="linux")] if let Some(sc)=&mut self.sc {sc.begin(now);}
        self.rack_link.begin_block(frames, self.player.evaluator.config.sample_rate);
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
                    self.synth.enable_mix_taps(selection.is_enabled() || self.rack_link.linked());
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
                AudioCommand::InstallPlugin { node, stage } => self.patch_host.install_plugin(node, stage),
                AudioCommand::RemovePlugin(node) => self.patch_host.remove_plugin(node),
                AudioCommand::SetDroidMemory(settings) => self.droid_memory.set_settings(settings),
                AudioCommand::ClearDroidMemory(bank) => self.droid_memory.clear(bank),
                AudioCommand::SetLanWord(word) => {
                    self.lan_word = word;
                    self.lan_remaining = if word.is_some() { (self.player.evaluator.config.sample_rate * 0.75) as u32 } else { 0 };
                }
                AudioCommand::SetRackLink(shared) => {
                    self.rack_link.install(shared);
                    self.synth.enable_mix_taps(self.rack_link.linked() || self.probe_selection.is_enabled());
                    self.synth.set_live_returns([[0.0; 2]; NUM_LANES], 0, 0);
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
                    #[cfg(target_os="linux")] if let Some(sc)=&mut self.sc {sc.project_changed();}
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
                    // Node IDs repeat between projects; the UI sends the new ones.
                    self.patch_host.remove_all_plugins();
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
        self.restarts = lanes | cv.retrigger_mask;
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
        frame.mixer_locks[lane] = preview.cell.mix;
        frame.gate_v[lane] = config.v_high;
        if std::mem::take(&mut preview.attack) {
            self.synth.retrigger_lanes(1 << lane);
            self.restarts |= 1 << lane;
        }
        frame
    }

    #[inline]
    fn next_output(&mut self) -> ((f32, f32), shader_bus::ReturnFrame) {
        if self.pending_next < self.pending_len {
            self.apply_due_midi();
        } else {
            self.frame_in_block = self.frame_in_block.saturating_add(1);
        }
        self.sample_clock += 1;
        let rack = self.rack_link.read();
        let own_fill = self.player.evaluator.fill_active;
        self.player.evaluator.fill_active |= rack.fill;
        let (mut cv, retrigger, tick, motion) = crate::gestures::step(
            &mut self.player, &self.patterns[..self.pattern_count], &self.gestures,
        );
        rack.apply(&mut cv.controls);
        let state = crate::gestures::State::resolve(motion, self.live_morph, self.live_pair,
            self.midi_output_audible_mask & !rack.muted, self.player.evaluator.fill_active);
        self.player.evaluator.fill_active = own_fill;
        crate::gestures::pair(&mut self.morph_bank, &mut self.compiled_morph, state.pair);
        let audible = !state.muted;
        // Rack's audio joins a lane like any other source, before its effects.
        let mut live = [[0.0; 2]; NUM_LANES];
        let rack_lane = rack.lane.map_or(0, |lane| {
            live[lane] = rack.audio;
            1 << lane
        });
        if self.rack_link.linked() {
            self.synth.set_live_returns(live, rack_lane, 0);
        }
        #[cfg(target_os="linux")]
        let (cv,retrigger) = if let Some(sc)=&mut self.sc {
            let replace = sc.observe(&cv,retrigger,audible,&self.player.evaluator.config);
            for (input, rack) in sc.inputs.iter().zip(&mut live) {
                for channel in 0..2 { rack[channel] += input[channel]; }
            }
            // A lane SuperCollider isn't using only carries Rack's audio.
            for (lane, input) in live.iter_mut().enumerate() {
                if sc.enabled() & (1 << lane) == 0 { *input = if rack.lane == Some(lane) { rack.audio } else { [0.0; 2] }; }
            }
            self.synth.set_live_returns(live, sc.enabled() | rack_lane, replace);
            let aligned=sc.align(cv,retrigger);
            // The live rack free-runs through JACK setup and idle time. Start
            // the first scored frame at the same phase as the offline rack.
            // Leave pause/resume and subsequent loops alone.
            if sc.first_play && aligned.0.run_v>2.5 {
                self.synth.reset_voices();
                sc.first_play=false;
            }
            aligned
        } else {(cv,retrigger)};
        self.synth.set_lane_audible_mask(audible);
        let changed = self.player.evaluator.playing &&
            self.pass.update(self.player.status(), retrigger, tick, state);
        if let Some(output) = &mut self.midi_output {
            output.observe(&cv, retrigger, !state.muted, &self.player.evaluator.config);
        }
        if self.last_transport_epoch != Some(cv.transport_epoch) {
            self.last_transport_epoch = Some(cv.transport_epoch);
            self.visual_epoch = self.visual_epoch.wrapping_add(1);
            if self.visual_mode == RunMode::Composition {
                self.scope_tap = AudioScopeTap::new(self.player.evaluator.config.sample_rate as f32);
                self.spectrum_tap.reset(self.player.evaluator.config.sample_rate as f32);
            }
        }
        if cv.run_v > 2.5 {
            let high = cv.bytebus_v[8] > 5.0;
            if high && !self.bus_clock_high {
                self.bus_publications = self.bus_publications.saturating_add(1);
            }
            self.bus_clock_high = high;
        }
        if self.lan_remaining > 0 { self.lan_remaining -= 1; }
        else { self.lan_word = None; }
        self.restarts = if retrigger { u8::MAX } else { cv.retrigger_mask };
        let render_cv = if self.midi_preview.iter().any(Option::is_some) {
            self.midi_frame(cv, retrigger)
        } else {
            if retrigger {
                self.synth.retrigger_gates();
            }
            cv
        };
        let render_cv = self.preview_step_frame(render_cv);
        let capture_timing = CaptureTiming::new(
            self.player.evaluator.config.sample_rate as u32,
            self.player.evaluator.config.bpm,
        );
        let tap = self.recorder.as_mut().and_then(|recorder| {
            recorder.tap(
                cv.beat,
                self.last_playing_beat,
                self.player.evaluator.playing,
                capture_timing,
            )
        });
        self.last_playing_beat = self.player.evaluator.playing.then_some(cv.beat);
        if retrigger && motion.is_some() && !self.playing_motion { self.smooth_morph = state.morph; }
        self.playing_motion = motion.is_some() && self.player.evaluator.playing;
        crate::gestures::slew(&mut self.smooth_morph, state.morph, self.morph_slew);
        let eff_morph = leviathan_dsp::control::resolve_morph_value(
            self.smooth_morph,
            &render_cv.controls,
        );
        // Probe controls use the score before the new return is latched.
        let return_controls = {
            let bank = self.compiled_morph.has_active_targets()
                .then_some(&*self.compiled_morph as &dyn MorphLookup);
            if bank.as_ref().is_some_and(|b| b.affects(leviathan_core::control::ControlTarget::Optical { parameter: 0 }))
                || !render_cv.controls.is_empty() {
                let values = leviathan_dsp::control::resolve_return_controls(
                    self.shader_keying.centre_norm(),
                    &render_cv.controls,
                    bank,
                    eff_morph,
                );
                shader_bus::ReturnControls::from_values(&values)
            } else {
                shader_bus::ReturnControls::base(&self.shader_keying)
            }
        };
        let shader_edge =
            self.shader
                .step(&cv, self.player.evaluator.config.ppqn, self.shader_lookup, return_controls);
        let shader_return = self.shader.output_frame(shader_edge);
        let eff_morph = self.shader_keying.mapping.blend(eff_morph, shader_return.address.map(|(_, word)| word));
        self.last_effective_morph = eff_morph;
        let morph_arg: MorphInput<'_> = self.compiled_morph.has_active_targets()
            .then_some((&*self.compiled_morph, eff_morph));
        let clips = self.clips.as_ref().map(|bank| self.clip_player.step(bank, &cv, false));
        let mut samples = self.takes.samples();
        samples.clip_lanes = clips.as_ref();
        samples.kit = Some(&self.kit);
        samples.extended_sampler = self.extended_sampler.as_deref().filter(|sampler| sampler.enabled).map(|sampler| sampler as _);
        samples.sampler_window = self.sampler_window;
        samples.convolution = self.convolution.host();
        samples.release_tails = Some(&self.release_tails);
        samples.splice_storage = Some(&self.splice_host);
        samples.droid_memory = Some(&self.droid_memory);
        samples.cz5000 = Some(&self.cz5000);
        samples.ion = Some(&self.ion);
        if self.patch_host.is_active() {
            samples.patch_host = Some(&self.patch_host);
        }
        samples.ot2_frame = shader_return.address;
        samples.shader_return = shader_return.patch_word();
        let (pair, capture) = self.synth.render_session_with_lan_word_and_morph(
            &render_cv, &samples, tap, &mut self.echo_storage, rack.voice_word.or(self.lan_word), morph_arg,
        );
        let audition = self.audition.step(self.player.evaluator.config.sample_rate);
        let optical_morph = morph_arg.filter(|(bank, _)| bank.affects(leviathan_core::control::ControlTarget::Optical { parameter: 0 }));
        if optical_morph.is_some() || !render_cv.controls.is_empty() {
            let eff_opt = leviathan_dsp::control::resolve_optical_params(
                self.optical_base_params,
                &render_cv.controls,
                optical_morph.map(|(bank, _)| bank),
                eff_morph,
            );
            self.optical_reader.set_params(eff_opt);
        } else {
            self.optical_reader.set_params(self.optical_base_params);
        }
        let optical = self
            .optical_reader
            .next_sample(self.player.evaluator.config.sample_rate as f32);
        if let (Some(producer), Some(mut mix)) = (&mut self.probe_stream, self.synth.mix_taps()) {
            if optical != (0.0, 0.0) {
                mix.master = [(pair.0 + optical.0).clamp(-1.0, 1.0), (pair.1 + optical.1).clamp(-1.0, 1.0)];
            }
            let mut nodes = [(0, [0.0; 2]); leviathan_dsp::patchbay::MAX_PATCH_NODES];
            let node_count = if self.probe_selection.patch || self.probe_selection.all {
                self.patch_host.probe_frames(&mut nodes)
            } else { 0 };
            let _ = producer.push(crate::live_probes::Frame {
                mix, nodes, node_count, selection: self.probe_selection,
                rate: self.player.evaluator.config.sample_rate as u32, epoch: self.probe_epoch,
            });
        }
        if let Some(recorder) = self.recorder.as_mut().filter(|_| tap.is_some()) {
            // Optical is part of the audible master. Monitor audition remains
            // excluded, and lane/BEND/modular taps retain their original scope.
            let capture = if tap == Some(leviathan_dsp::CaptureTap::Master)
                && optical != (0.0, 0.0)
            {
                [(pair.0 + optical.0).clamp(-1.0, 1.0),
                 (pair.1 + optical.1).clamp(-1.0, 1.0)]
            } else {
                capture
            };
            recorder.push(capture);
        }
        let pair = if audition == [0.0; 2] && optical == (0.0, 0.0) {
            pair
        } else {
            (
                (pair.0 + audition[0] + optical.0).clamp(-1.0, 1.0),
                (pair.1 + audition[1] + optical.1).clamp(-1.0, 1.0),
            )
        };
        self.scope_tap.push_stereo(pair.0, pair.1);
        self.spectrum_tap.push_stereo(pair.0, pair.1);
        if self.audio_reactive {
            self.analysis_block[self.analysis_cursor] = [pair.0, pair.1];
            self.analysis_cursor += 1;
            if self.analysis_cursor >= self.analysis_block.len() {
                self.latest_analysis = self.audio_analyzer.process(
                    &self.analysis_block,
                    self.player.evaluator.config.sample_rate as f32,
                );
                self.analysis_cursor = 0;
            }
        }
        if let Some(stream) = &mut self.visual_stream {
            stream.observe(self.visual_mode, self.visual_epoch, cv.sample_position,
                self.player.evaluator.config.sample_rate as u32, cv, || crate::visual_timeline::VisualInputs {
                    scope: {
                    let mut scope = crate::patch_host::PatchHostBox::visual_scope(Some(&self.patch_host), self.scope_tap.with_prism(self.synth.prism_snapshot()));
                    self.spectrum_tap.write(&mut scope);
                    scope
                },
                    morph: leviathan_gpu::visual_control::VisualMorphState::capture(&*self.compiled_morph, eff_morph),
                    audio: leviathan_gpu::AudioUniforms::from_analysis(
                        self.latest_analysis.level, self.latest_analysis.low, self.latest_analysis.mid,
                        self.latest_analysis.high, self.latest_analysis.onset, self.audio_reactive),
                    optical: crate::project::OpticalReaderSettings::from(self.optical_reader.params()).scan_config(),
                });
        }
        self.tel_divider = self.tel_divider.wrapping_add(1);
        // The scope ring can fill between a pass start and the next MIDI
        // event. Preserve their order without growing the queue on the RT path.
        if changed {
            if self.pending_gestures.len() == self.pending_gestures.capacity() {
                // A serial gap tells the UI to stop at its last reliable point.
                self.pending_gestures.clear();
            }
            self.pending_gestures.push_back(self.pass);
        }
        let telemetry_due = !self.pending_gestures.is_empty() || shader_edge
            || retrigger
            || cv.retrigger_mask != 0
            || cv.note_on_mask != 0
            || cv.note_off_mask != 0
            || cv.gate_v != self.last_reported_gates
            || (self.tel_divider & 255) == 0;
        // Leave the FIFO, publication triggers and accumulated peaks intact.
        // A stalled UI must not make us assemble a full scope snapshot for a
        // push that is already known to fail. Only a successful push acks it.
        if telemetry_due && !self.tel_tx.is_full() {
            #[cfg(test)]
            { self.telemetry_snapshots += 1; }
            let telemetry = AudioTelemetry {
                muse_lights:self.synth.muse_lights(),
                render_health: self.render_health,
                generation: self.generation,
                cv,
                song: self.player.status(),
                pass: self.pending_gestures.front().copied().unwrap_or(self.pass),
                more_gestures: self.pending_gestures.len() > 1,
                master: self.synth.master_peaks(),
                bus_peaks: self.synth.bus_peaks(),
                scope: {
                    let mut scope = crate::patch_host::PatchHostBox::visual_scope(Some(&self.patch_host), self.scope_tap.with_prism(self.synth.prism_snapshot()));
                    self.spectrum_tap.write(&mut scope);
                    scope
                },
                playing: self.player.evaluator.playing,
                play_request: self.play_request,
                capture_stage: self.recorder.as_ref().map_or(Stage::Idle, Recorder::stage),
                capture_beats_left: self
                    .recorder
                    .as_ref()
                    .and_then(|recorder| recorder.beats_left(cv.beat)),
                capture_timing,
                transport_position: if self.player.evaluator.playing {
                    (cv.beat, cv.row)
                } else {
                    self.player
                        .cursor_position(&self.patterns[..self.pattern_count])
                },
                routed_byte: self.synth.routed_byte(),
                bus_publications: self.bus_publications,
                echo_timing: self.synth.echo_timing(),
                kit_sounding: self.synth.kit_sounding(),
                clips_sounding: self.clip_player.sounding(),
                midi_clock_bpm: self.clock.bpm.filter(|_| self.clock.active(self.sample_clock)),
                shader: self.shader.status(),
                patch: self.patch_host.telemetry(),
                cables: self.patch_host.cable_report(),
                droid_memory_seconds: self.droid_memory.durations(),
                gesture: motion,
                effective_morph: self.last_effective_morph,
                optical: self.optical_reader.params(),
                analysis: self.latest_analysis,
            };
            // Carry the interval's peaks forward if the UI hasn't drained its ring yet.
            if self.tel_tx.push(telemetry).is_ok() {
                self.pending_gestures.pop_front();
                self.last_reported_gates = cv.gate_v;
                self.synth.clear_master_peaks();
            }
        }
        if let Some(taps) = self.synth.mix_taps().filter(|_| self.rack_link.linked()) {
            self.rack_link.write(&render_cv, self.restarts, audible, &taps, pair, self.patch_host.rack_timing());
        }
        let pair = if self.rack_link.quiet() { (0.0, 0.0) } else { pair };
        #[cfg(target_os="linux")] let pair=if let Some(sc)=&mut self.sc {sc.output(pair.into()).into()} else {pair};
        (pair, shader_return)
    }

    #[cfg(test)]
    fn next_stereo(&mut self) -> (f32, f32) {
        self.next_output().0
    }

    #[cfg(test)]
    fn render_output<T: Copy>(
        &mut self,
        data: &mut [T],
        channels: usize,
        shader_cv: bool,
        convert: fn(f32) -> T,
        silence: T,
    ) {
        let started = Instant::now();
        self.render_output_timed(data, channels, shader_cv, convert, silence, started, Some(started));
    }

    fn render_output_timed<T: Copy>(
        &mut self,
        data: &mut [T],
        channels: usize,
        shader_cv: bool,
        convert: fn(f32) -> T,
        silence: T,
        started: Instant,
        playback_at: Option<Instant>,
    ) {
        debug_assert!(channels > 0 && (!shader_cv || channels >= SHADER_CV_OUTPUT_CHANNELS));
        let frames_in_block = data.len() / channels;
        self.begin_block_timed(frames_in_block, started, playback_at);
        let used_channels = if shader_cv {
            SHADER_CV_OUTPUT_CHANNELS
        } else {
            channels.min(2)
        };
        let mut frames = data.chunks_exact_mut(channels);
        for frame in &mut frames {
            let ((left, right), shader_return) = self.next_output();
            frame[0] = convert(left);
            if let Some(channel) = frame.get_mut(1) {
                *channel = convert(right);
            }
            if shader_cv {
                for (channel, value) in frame[2..used_channels]
                    .iter_mut()
                    .zip(shader_return.cv_samples())
                {
                    *channel = convert(value);
                }
            }
            frame[used_channels..].fill(silence);
        }
        frames.into_remainder().fill(silence);
        self.render_health.observe(frames_in_block,
            self.player.evaluator.config.sample_rate as u32, started.elapsed());
    }
}

const PREFERRED_BLOCK_FRAMES: u32 = 256;
const SHADER_CV_OUTPUT_CHANNELS: usize = 2 + shader_bus::CV_CHANNELS;
const SHADER_CV_DEVICE_ENV: &str = "LEVIATHAN_SHADER_CV_OUT";
const SHADER_CV_RATE_ENV: &str = "LEVIATHAN_SHADER_CV_RATE";
/// Device names shown when the requested shader CV output is missing.
const SHADER_CV_LISTED_OUTPUTS: usize = 6;
/// Longest device name shown in that list; ALSA descriptions run long.
const SHADER_CV_LISTED_NAME_CHARS: usize = 28;

/// Parses `LEVIATHAN_SHADER_CV_RATE`. A device's default rate can differ from
/// the rate its audio server runs at (PipeWire's ALSA device reports 44.1 kHz
/// while the graph runs at 48 kHz), and a resampler smears one-sample strobes
/// and rings the 0/1 rails, so the rate can be pinned.
fn shader_cv_rate(value: Option<&str>) -> Result<Option<u32>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    match value.trim().parse::<u32>() {
        Ok(rate) if (8_000..=384_000).contains(&rate) => Ok(Some(rate)),
        _ => Err(format!("{SHADER_CV_RATE_ENV} must be a sample rate in Hz, got {value:?}")),
    }
}

fn shader_cv_settings(
    var: impl Fn(&str) -> Result<String, VarError>,
) -> Result<Option<(String, Option<u32>)>, String> {
    let name = match var(SHADER_CV_DEVICE_ENV) {
        Ok(name) => name,
        Err(VarError::NotPresent) => return Ok(None),
        Err(VarError::NotUnicode(_)) => {
            return Err("Shader CV output device name must be UTF-8".into());
        }
    };
    let rate = match var(SHADER_CV_RATE_ENV) {
        Ok(value) => shader_cv_rate(Some(&value))?,
        Err(VarError::NotPresent) => None,
        Err(VarError::NotUnicode(_)) => return Err(format!("{SHADER_CV_RATE_ENV} must be UTF-8")),
    };
    Ok(Some((name, rate)))
}

/// Unique output names in enumeration order, at most `SHADER_CV_LISTED_OUTPUTS`
/// of them, so a long ALSA list stays on one status line.
fn summarize_outputs(names: &[String]) -> String {
    let mut unique: Vec<&str> = Vec::new();
    for name in names {
        if !unique.contains(&name.as_str()) {
            unique.push(name);
        }
    }
    let shown = unique.len().min(SHADER_CV_LISTED_OUTPUTS);
    let clip = |name: &str| -> String {
        if name.chars().count() > SHADER_CV_LISTED_NAME_CHARS {
            let head: String = name.chars().take(SHADER_CV_LISTED_NAME_CHARS - 1).collect();
            format!("{}…", head.trim_end())
        } else {
            name.to_owned()
        }
    };
    let mut summary = unique[..shown].iter().map(|name| clip(name)).collect::<Vec<_>>().join(", ");
    if unique.len() > shown {
        summary.push_str(&format!(" … +{} more", unique.len() - shown));
    }
    summary
}

fn build_stream<T: cpal::SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shader_cv: bool,
    convert: fn(f32) -> T,
    silence: T,
) -> Result<(cpal::Stream, rtrb::Producer<Box<RtAudioWorker>>), String> {
    let (worker_tx, mut worker_rx) = rtrb::RingBuffer::new(1);
    let channels = usize::from(config.channels).max(1);
    let mut worker: Option<Box<RtAudioWorker>> = None;
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], info| {
                let started = Instant::now();
                let timestamp = info.timestamp();
                let playback_at = timestamp.playback.duration_since(&timestamp.callback)
                    .and_then(|latency| started.checked_add(latency));
                if worker.is_none() {
                    worker = worker_rx.pop().ok();
                }
                let Some(worker) = worker.as_mut() else {
                    data.fill(silence);
                    return;
                };
                worker.render_output_timed(data, channels, shader_cv, convert, silence, started, playback_at);
            },
            |err| eprintln!("leviathan audio stream error: {err}"),
            None,
        )
        .map_err(|e| format!("Stream init failed: {e}"))?;
    Ok((stream, worker_tx))
}

fn shader_cv_config(
    configs: impl Iterator<Item = cpal::SupportedStreamConfigRange>,
    preferred_rate: u32,
) -> Option<cpal::SupportedStreamConfig> {
    configs
        .filter(|config| {
            config.sample_format() == cpal::SampleFormat::F32
                && usize::from(config.channels()) >= SHADER_CV_OUTPUT_CHANNELS
        })
        .map(|config| {
            let rate = preferred_rate.clamp(config.min_sample_rate(), config.max_sample_rate());
            config.with_sample_rate(rate)
        })
        .min_by_key(|config| (config.sample_rate().abs_diff(preferred_rate), config.channels()))
}

fn select_shader_cv_output(
    host: &cpal::Host,
    name: &str,
    rate: Option<u32>,
) -> Result<(cpal::Device, cpal::SupportedStreamConfig), String> {
    let devices = host
        .output_devices()
        .map_err(|e| format!("Audio outputs unavailable ({e})"))?;
    let mut names = Vec::new();
    let mut selected = None;
    for device in devices {
        let Ok(description) = device.description() else {
            continue;
        };
        if description.name() == name {
            if selected.is_some() {
                return Err(format!(
                    "More than one shader CV output is named {name:?}; choose a device with a unique name"
                ));
            }
            selected = Some(device);
        }
        names.push(description.name().to_owned());
    }
    let device = selected.ok_or_else(|| {
        let available = summarize_outputs(&names);
        format!("Shader CV output {name:?} unavailable · Outputs [{available}]")
    })?;
    let preferred_rate = rate.unwrap_or_else(|| {
        device
            .default_output_config()
            .map_or(48_000, |config| config.sample_rate())
    });
    let configs = device
        .supported_output_configs()
        .map_err(|e| format!("Shader CV output formats unavailable ({e})"))?;
    let config = shader_cv_config(configs, preferred_rate).ok_or_else(|| {
        format!("Shader CV output {name:?} needs at least {SHADER_CV_OUTPUT_CHANNELS} float channels")
    })?;
    if let Some(rate) = rate {
        if config.sample_rate() != rate {
            return Err(format!("Shader CV output {name:?} cannot run at {rate} Hz"));
        }
    }
    Ok((device, config))
}

pub type AudioStream = Box<dyn std::any::Any>;
#[cfg(target_os="linux")]
#[path="sc_jack.rs"]
mod sc_jack;
#[cfg(target_os = "linux")]
pub(crate) use sc_jack::PendingJack;

pub fn try_start_audio(
    initial_pattern: &Pattern,
    cmd_rx: rtrb::Consumer<AudioCommand>,
    tel_tx: rtrb::Producer<AudioTelemetry>,
    midi_events: MidiReceiver,
    recorder: Recorder,
) -> Result<(AudioStream, String, u32), String> {
    let shader_output = shader_cv_settings(|name| std::env::var(name))?;
    #[cfg(target_os="linux")]
    if std::env::var_os("LEV_SC_PORT").is_some() && shader_output.is_none() {
        return sc_jack::start(move |rate, block| {
            let mut w=Box::new(RtAudioWorker::new(initial_pattern, rate as f64, cmd_rx, tel_tx, Some(midi_events)));
            w.sc=Some(crate::sc_lane::Lane::new(rate as f64,block).ok_or("SC control port unavailable")?);
            w.recorder=Some(recorder);
            Ok(w)
        });
    }
    let host = cpal::default_host();
    let (device, supported) = if let Some((name, rate)) = &shader_output {
        select_shader_cv_output(&host, name, *rate)?
    } else {
        let device = host
            .default_output_device()
            .ok_or_else(|| "Offline UI clock (no audio device)".to_string())?;
        let supported = device
            .default_output_config()
            .map_err(|e| format!("Audio config unavailable: {e}"))?;
        (device, supported)
    };
    let shader_cv = shader_output.is_some();
    let sample_format = supported.sample_format();
    // Ask for 256-frame blocks (about 5 ms at 48 kHz) where the device allows
    // it: MIDI plays one block late but on its exact sample, so a short block
    // keeps that latency small. Fall back to the device's default block.
    let fixed = match supported.buffer_size() {
        cpal::SupportedBufferSize::Range { min, max } => {
            (*min..=*max).contains(&PREFERRED_BLOCK_FRAMES).then_some(PREFERRED_BLOCK_FRAMES)
        }
        cpal::SupportedBufferSize::Unknown => Some(PREFERRED_BLOCK_FRAMES),
    };
    let mut config: cpal::StreamConfig = supported.into();
    let sample_rate = config.sample_rate as f64;
    let channels = (config.channels as usize).max(1);

    let build = |config: &cpal::StreamConfig| {
        match sample_format {
            cpal::SampleFormat::F32 => build_stream(&device, config, shader_cv, |v| v, 0.0f32),
            cpal::SampleFormat::I16 => build_stream(
                &device, config, shader_cv,
                |v| (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16, 0i16,
            ),
            cpal::SampleFormat::U16 => build_stream(
                &device, config, shader_cv,
                |v| ((v.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32) as u16, u16::MAX / 2,
            ),
            other => Err(format!("Unsupported sample format: {other:?}")),
        }
    };
    let mut block = "device-default buffer".to_string();
    let (stream, mut worker_tx) = match fixed {
        Some(frames) => {
            config.buffer_size = cpal::BufferSize::Fixed(frames);
            match build(&config) {
                Ok(stream) => {
                    block = format!("requested {frames}-frame buffer");
                    stream
                }
                Err(_) => {
                    config.buffer_size = cpal::BufferSize::Default;
                    build(&config)?
                }
            }
        }
        None => build(&config)?,
    };

    // The callback receives one pointer before playback starts. Device setup
    // and fallback can finish before any of the worker's storage is allocated.
    let mut worker = Box::new(RtAudioWorker::new(initial_pattern, sample_rate, cmd_rx, tel_tx, Some(midi_events)));
    worker.recorder = Some(recorder);
    worker_tx.push(worker).map_err(|_| "Audio worker handoff failed".to_string())?;
    stream
        .play()
        .map_err(|e| format!("Audio play failed: {e}"))?;
    let mut label = format!("cpal {sample_rate:.0} Hz ({channels} ch, {block})");
    if let Some((name, _)) = shader_output {
        label.push_str(&format!(" · {name} · Shader CV 3–{SHADER_CV_OUTPUT_CHANNELS}"));
    }
    Ok((Box::new(stream), label, config.sample_rate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{ExportJob, ExportRequest, ExportSettings};
    use crate::lane_mix::LaneMix;
    use crate::midi::MidiControls;
    use crate::wav::{sample_peaks, DecodedWav, WavEncoding};
    use leviathan_core::PlaybackRate;

    #[cfg(not(target_os = "android"))]
    #[test]
    fn rack_link_reset_discards_a_note_still_in_plugin_compensation() {
        use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchSource};
        let (tx, rx) = rtrb::RingBuffer::new(16);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut pattern = Pattern { length: 2, ..Default::default() };
        pattern.lanes[0][0] = NoteCell {
            active: true, midi: 60, velocity: 100, gate_fraction: 1.0, ..Default::default()
        };
        let (plugin, stage) = leviathan_plugins::load_test_gain(None);
        let delay = plugin.latency() as usize;
        let mut worker = RtAudioWorker::new(&pattern, 48_000.0, rx, tel_tx, None);
        let mut graph = PatchGraph { node_count: 1, cable_count: 2, aux_gain: 1.0, ..Default::default() };
        graph.nodes[0].id = 9;
        graph.nodes[0].module = PatchModule::Plugin;
        graph.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(1), dest: PatchDest::NodeIn { node_id: 9, port: 0 },
        };
        graph.cables[1] = PatchCable {
            source: PatchSource::NodeOut { node_id: 9, port: 0 }, dest: PatchDest::MasterAuxReturn,
        };
        worker.patch_host.set_graph(&graph).unwrap();
        worker.patch_host.install_plugin(9, Box::new(stage));
        let shared = crate::rack_link::Shared::test_link();
        let mut control = AudioControl::new(tx);
        control.send(AudioCommand::SetRackLink(Some(shared.clone())));
        control.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        assert!(delay > 32);
        worker.begin_block(32, Instant::now());
        for _ in 0..32 { worker.next_stereo(); }
        control.send(AudioCommand::SetPlaying { playing: false, request: 2 });
        control.send(AudioCommand::Reset);
        worker.begin_block(256, Instant::now());
        for _ in 0..256 { worker.next_stereo(); }
        // Release tails are fine. A delayed gate, restart or RUN pulse is not.
        for i in 0..288 {
            assert_eq!(shared.output_flags(i) & 0x10101, 0, "stale note at frame {i}");
        }
        control.send(AudioCommand::SetPlaying { playing: true, request: 3 });
        worker.begin_block(256, Instant::now());
        for _ in 0..256 { worker.next_stereo(); }
        let onset = (288..544).find(|&i| shared.output_flags(i) & 1 != 0);
        assert_eq!(onset, Some(288 + delay));
    }

    #[test]
    fn performance_take_worker_keeps_start_state_across_a_full_telemetry_queue() {
        let (tx, rx) = rtrb::RingBuffer::new(16);
        let (mut tel_tx, mut tel_rx) = rtrb::RingBuffer::new(1);
        assert!(tel_tx.push(AudioTelemetry::default()).is_ok());
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&midi_output_pattern(), 48_000.0, rx, tel_tx, None);
        audio.send(AudioCommand::SetLaneAudibleMask(0xFE));
        audio.send(AudioCommand::SetFill(true));
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        worker.begin_block(1, Instant::now());
        worker.next_stereo();
        let mut expected = crate::performance_take::Pass::default();
        expected.start(worker.player.status(), 0xFE, true);
        tel_rx.pop().unwrap();
        audio.send(AudioCommand::SetLaneAudibleMask(0xFF));
        audio.send(AudioCommand::SetFill(false));
        worker.begin_block(256, Instant::now());
        for _ in 0..256 { worker.next_stereo(); }
        let first = tel_rx.pop().unwrap();
        assert_eq!(first.pass, expected);
        assert!(first.more_gestures);
        worker.next_stereo();
        let next = tel_rx.pop().unwrap();
        assert_ne!(next.pass, expected);
        assert!(!next.more_gestures);
    }

    fn midi_output_worker(pattern: Pattern) -> (crate::midi_output::Controller, AudioControl, RtAudioWorker) {
        midi_output_worker_at_rate(pattern, 48_000.0)
    }

    fn midi_output_worker_at_rate(pattern: Pattern, sample_rate: f64) -> (crate::midi_output::Controller, AudioControl, RtAudioWorker) {
        let (controller, producer) = crate::midi_output::Controller::new();
        let (tx, rx) = rtrb::RingBuffer::new(16);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&pattern, sample_rate, rx, tel_tx, None);
        audio.send(AudioCommand::InstallMidiOutput(producer));
        worker.begin_block(0, Instant::now());
        (controller, audio, worker)
    }

    fn midi_output_config(clock: bool) -> crate::midi_output::Config {
        crate::midi_output::Config {
            clock, channels: [Some(0), None, None, None, None, None, None, None], offset_ms: 0,
        }
    }

    fn midi_output_pattern() -> Pattern {
        let mut pattern = Pattern { length: 2, ..Pattern::default() };
        pattern.lanes[0][0] = NoteCell {
            active: true, midi: 60, velocity: 100, gate_fraction: 1.0, ..NoteCell::default()
        };
        pattern.lanes[0][1] = NoteCell { midi: 64, ..pattern.lanes[0][0] };
        pattern
    }

    #[test]
    fn midi_output_deadlines_follow_playback_prediction_and_offsets_across_blocks() {
        use std::time::Duration;
        for rate in [44_100.0, 48_000.0, 96_000.0] {
            let (mut output, mut audio, mut worker) = midi_output_worker_at_rate(midi_output_pattern(), rate);
            output.test_connect();
            output.arm(midi_output_config(true)).unwrap();
            audio.send(AudioCommand::SetBpm(120.0));
            audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
            let started = Instant::now();
            let playback_at = started + Duration::from_millis(12);
            let mut total = 0;
            for frames in [1, 127, 511, 64, 1024, 288] {
                let offset = Duration::from_secs_f64(total as f64 / rate);
                let mut data = vec![0.0; frames * 2];
                worker.render_output_timed(&mut data, 2, false, |value| value, 0.0,
                    started + offset, Some(playback_at + offset));
                total += frames;
            }
            let packets = output.drain_for_test();
            let clocks: Vec<_> = packets.iter().filter(|packet| packet.bytes == [0xf8]).map(|packet| packet.at).collect();
            let expected: Vec<_> = (0..).map(|tick| (tick as f64 * rate / 48.0 - 1e-9).ceil().max(0.0) as usize)
                .take_while(|&sample| sample < total)
                .map(|sample| playback_at + Duration::from_secs_f64(sample as f64 / rate)).collect();
            assert_eq!(clocks.len(), expected.len(), "rate={rate}");
            for (actual, expected) in clocks.iter().zip(&expected) {
                let error = actual.saturating_duration_since(*expected).max(expected.saturating_duration_since(*actual));
                assert!(error <= Duration::from_nanos(1), "rate={rate}, error={error:?}");
            }
            let attack = packets.iter().find(|packet| packet.bytes == [0x90, 60, 100]).unwrap();
            assert_eq!(attack.at, playback_at);
            assert_eq!(packets.iter().filter(|packet| packet.bytes == [0xfa]).count(), 1);
            assert!(output.status().armed);
        }
    }

    #[test]
    fn midi_output_rejects_running_arm_but_accepts_arm_before_queued_play() {
        let (mut output, mut audio, mut worker) = midi_output_worker(midi_output_pattern());
        output.test_connect();
        worker.player.evaluator.playing = true;
        output.arm(midi_output_config(false)).unwrap();
        worker.begin_block(1, Instant::now());
        worker.next_stereo();
        let status = output.status();
        assert!(!status.armed);
        assert_eq!(status.fault, Some(crate::midi_output::Fault::TransportRunning));
        assert!(output.drain_for_test().is_empty());

        worker.player.evaluator.playing = false;
        output.arm(midi_output_config(false)).unwrap();
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        worker.begin_block(1, Instant::now());
        worker.next_stereo();
        assert!(output.status().armed);
        assert_eq!(output.status().fault, None);
        assert_eq!(output.drain_for_test().iter().map(|packet| packet.bytes.clone()).collect::<Vec<_>>(), [vec![0x90, 60, 100]]);
    }

    #[test]
    fn midi_output_clock_master_ignores_input_transport_even_when_armed_mid_block() {
        let (mut output, _audio, mut worker) = midi_output_worker(midi_output_pattern());
        output.test_connect();
        worker.begin_block(1, Instant::now());
        // UI Enable can race an input event after the block-entry snapshot.
        output.arm(midi_output_config(true)).unwrap();
        worker.clock.armed = Some(MidiEvent::Start);
        worker.handle_midi(MidiEvent::Start);
        worker.handle_midi(MidiEvent::Continue);
        assert!(!worker.player.evaluator.playing);
        assert_eq!(worker.clock.armed, None);
        let bpm = worker.player.evaluator.config.bpm;
        for _ in 0..8 {
            worker.sample_clock += 1000;
            worker.handle_midi(MidiEvent::Clock);
        }
        assert_eq!(worker.player.evaluator.config.bpm, bpm);
        worker.player.evaluator.playing = true;
        worker.handle_midi(MidiEvent::Stop);
        assert!(worker.player.evaluator.playing);

        // A notes-only route permits input transport, so the next callback
        // must reject an arm if that Start raced the UI's paused telemetry.
        output.disarm();
        worker.player.evaluator.playing = false;
        worker.begin_block(1, Instant::now());
        output.arm(midi_output_config(false)).unwrap();
        worker.handle_midi(MidiEvent::Start);
        assert!(worker.player.evaluator.playing);
        worker.begin_block(1, Instant::now());
        assert_eq!(output.status().fault, Some(crate::midi_output::Fault::TransportRunning));
        assert!(!output.status().armed);
    }

    #[test]
    fn midi_output_reset_seek_and_project_load_retire_old_generations() {
        let (mut output, mut audio, mut worker) = midi_output_worker(midi_output_pattern());
        output.test_connect();
        output.arm(midi_output_config(true)).unwrap();
        audio.send(AudioCommand::SetBpm(120.0));
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        worker.begin_block(1, Instant::now());
        worker.next_stereo();
        let first = output.drain_for_test();
        let first_generation = first[0].generation;

        audio.send(AudioCommand::Reset);
        worker.begin_block(1, Instant::now());
        worker.next_stereo();
        let reset = output.drain_for_test();
        assert!(reset.iter().all(|packet| packet.generation != first_generation));
        assert_eq!(reset.iter().map(|packet| packet.bytes.clone()).collect::<Vec<_>>(),
            [vec![0xfa], vec![0xf8], vec![0x90, 60, 100]]);
        assert!(output.status().armed);

        audio.send(AudioCommand::PlayFromRow { pattern: 0, row: 1, request: 2 });
        worker.begin_block(1, Instant::now());
        worker.next_stereo();
        let seek = output.drain_for_test();
        assert!(seek.iter().all(|packet| packet.generation != reset[0].generation));
        assert_eq!(seek.iter().map(|packet| packet.bytes.clone()).collect::<Vec<_>>(),
            [vec![0xf2, 1, 0], vec![0xfb], vec![0xf8], vec![0x90, 64, 100]]);

        let project = modular_test_project();
        audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&project, 23))));
        worker.begin_block(1, Instant::now());
        worker.next_stereo();
        assert!(!output.status().armed);
        assert!(!worker.player.evaluator.playing);
        assert!(output.drain_for_test().is_empty());
    }

    #[test]
    fn midi_output_mute_commands_release_and_restore_held_score_notes() {
        let (mut output, mut audio, mut worker) = midi_output_worker(midi_output_pattern());
        output.test_connect();
        output.arm(midi_output_config(false)).unwrap();
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        worker.begin_block(1, Instant::now());
        worker.next_stereo();
        assert_eq!(output.drain_for_test()[0].bytes, [0x90, 60, 100]);
        for (mask, expected) in [(0x3e, [0x80, 60, 0]), (0x3f, [0x90, 60, 100])] {
            audio.send(AudioCommand::SetLaneAudibleMask(mask));
            worker.begin_block(1, Instant::now());
            worker.next_stereo();
            assert_eq!(output.drain_for_test()[0].bytes, expected);
        }
    }

    #[test]
    fn midi_output_uses_score_before_midi_audition_and_does_not_echo_it() {
        let (mut output, mut audio, mut worker) = midi_output_worker(midi_output_pattern());
        output.test_connect();
        output.arm(midi_output_config(false)).unwrap();
        worker.begin_block(32, Instant::now());
        worker.handle_midi(MidiEvent::NoteOn { key: MidiKey { channel: 4, note: 72 }, velocity: 110 });
        let energy: f32 = (0..32).map(|_| {
            let (left, right) = worker.next_stereo(); left.abs() + right.abs()
        }).sum();
        assert!(energy > 0.0);
        assert!(output.drain_for_test().is_empty());
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        worker.begin_block(1, Instant::now());
        worker.next_stereo();
        assert_eq!(output.drain_for_test()[0].bytes, [0x90, 60, 100]);
        assert_eq!(worker.midi_preview[0].unwrap().key.unwrap().note, 72);
    }

    #[test]
    fn midi_output_enabled_and_disabled_preserve_exact_audio_pcm() {
        for armed in [false, true] {
            let pattern = midi_output_pattern();
            let (mut output, mut audio, mut worker) = midi_output_worker(pattern.clone());
            let (_tx, rx) = rtrb::RingBuffer::new(1);
            let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(1);
            let mut baseline = RtAudioWorker::new(&pattern, 48_000.0, rx, tel_tx, None);
            baseline.player.evaluator.playing = true;
            if armed {
                output.test_connect();
                output.arm(midi_output_config(true)).unwrap();
            }
            audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
            let mut expected = [0.0; 1024];
            let mut actual = [0.0; 1024];
            for _ in 0..4 {
                baseline.render_output(&mut expected, 2, false, |value| value, 0.0);
                worker.render_output(&mut actual, 2, false, |value| value, 0.0);
                assert_eq!(actual, expected, "armed={armed}");
            }
            assert_eq!(!output.drain_for_test().is_empty(), armed);
        }
    }

    #[test]
    fn shader_cv_rate_override_parses_hz() {
        assert_eq!(shader_cv_rate(None), Ok(None));
        assert_eq!(shader_cv_rate(Some("48000")), Ok(Some(48_000)));
        assert_eq!(shader_cv_rate(Some(" 96000 ")), Ok(Some(96_000)));
        for bad in ["", "48k", "0", "1000000", "-48000"] {
            assert!(shader_cv_rate(Some(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn shader_cv_rate_requires_a_selected_cv_output() {
        let disabled = shader_cv_settings(|key| {
            assert_eq!(key, SHADER_CV_DEVICE_ENV);
            Err(VarError::NotPresent)
        });
        assert_eq!(disabled, Ok(None));

        let selected = |rate: &str| {
            shader_cv_settings(|key| match key {
                SHADER_CV_DEVICE_ENV => Ok("CV loopback".into()),
                SHADER_CV_RATE_ENV => Ok(rate.to_owned()),
                _ => unreachable!("Unexpected environment key {key}"),
            })
        };
        assert!(selected("1000").is_err());
        assert_eq!(selected("48000"), Ok(Some(("CV loopback".into(), Some(48_000)))));
    }

    #[test]
    fn missing_output_lists_unique_names_briefly() {
        let names: Vec<String> = ["A", "B", "A", "C", "B"].iter().map(|s| s.to_string()).collect();
        assert_eq!(summarize_outputs(&names), "A, B, C");
        let many: Vec<String> = (0..30).map(|i| format!("dev{}", i % 12)).collect();
        let summary = summarize_outputs(&many);
        assert_eq!(summary, "dev0, dev1, dev2, dev3, dev4, dev5 … +6 more");
        let long = vec!["Discard all samples (playback) or generate zero samples (capture)".to_string()];
        assert_eq!(summarize_outputs(&long), "Discard all samples (playba…");
    }

    #[test]
    fn shader_cv_output_uses_float_channels_at_the_device_rate() {
        use cpal::{SampleFormat, SupportedBufferSize, SupportedStreamConfigRange};

        let format = |channels, max_rate, format| {
            SupportedStreamConfigRange::new(
                channels, 44_100, max_rate, SupportedBufferSize::Unknown, format,
            )
        };
        let configs = [
            format(8, 48_000, SampleFormat::F32),
            format(12, 48_000, SampleFormat::I16),
            format(12, 44_100, SampleFormat::F32),
            format(16, 96_000, SampleFormat::F32),
            format(32, 96_000, SampleFormat::F32),
        ];
        assert!(shader_cv_config(configs[..2].iter().cloned(), 48_000).is_none());
        let selected = shader_cv_config(configs.iter().cloned(), 48_000).unwrap();
        assert_eq!(selected.sample_format(), SampleFormat::F32);
        assert_eq!(selected.channels(), 16);
        assert_eq!(selected.sample_rate(), 48_000);

        let selected = shader_cv_config(configs.into_iter(), 44_100).unwrap();
        assert_eq!(selected.channels(), 12);
        assert_eq!(selected.sample_rate(), 44_100);
    }

    #[test]
    fn live_return_reaches_lane_and_master_recorders_after_insert() {
        use leviathan_dsp::{CaptureTap,lane_fx::InsertKind};
        let capture = |tap, wet| {
            let (tx, rx) = rtrb::RingBuffer::new(8);
            let (tel_tx, _telemetry) = rtrb::RingBuffer::new(8);
            let (mut port, recorder) = Recorder::channel();
            let mut control = AudioControl::new(tx);
            let mut worker = RtAudioWorker::new(&Pattern::default(),48000.,rx,tel_tx,None);
            worker.recorder = Some(recorder);
            control.send(AudioCommand::SetBpm(120.0));
            control.send(AudioCommand::SetPlaying { playing:true, request:1 });
            if wet {
                control.send(AudioCommand::SetLaneInsert {lane:5,insert:LaneInsert {kind: InsertKind::RingMod,mix:1.,..Default::default()}});
            }
            worker.drain_commands();
            assert!(port.request(0,tap,1,CaptureTiming::new(48000,120.)));
            control.send(AudioCommand::ArmCapture);
            worker.drain_commands();
            let mut frame = [[0.;2];NUM_LANES];
            for n in 0..50000 {
                frame[5]=[(n as f32*0.05).sin()*0.2,(n as f32*0.07).sin()*0.1];
                worker.synth.set_live_returns(frame,32,32);
                worker.next_stereo();
                if let Some(done)=port.poll(){
                    assert!(matches!(done.outcome,crate::capture::Outcome::Complete(48000)));
                    return done.frames;
                }
            }
            panic!("capture timed out");
        };
        for tap in [CaptureTap::Lane(5), CaptureTap::Master] {
            let dry=capture(tap,false);
            let wet=capture(tap,true);
            assert!(wet.iter().any(|s| s[0]!=0 && s[1]!=0));
            assert_ne!(wet,dry);
        }
        assert!(capture(CaptureTap::Lane(4),false).iter().all(|s| *s==[0,0]));
    }

    #[test]
    fn exact_capacity_capture_completes_on_real_worker_beat_boundaries() {
        for (rate, beats) in [(48_000, 8), (96_000, 4)] {
            for lead_in in [0, 12_345] {
                let (tx, rx) = rtrb::RingBuffer::new(8);
                let (tel_tx, mut telemetry) = rtrb::RingBuffer::new(8);
                let (mut port, recorder) = Recorder::channel();
                let mut audio = AudioControl::new(tx);
                let mut worker = RtAudioWorker::new(&Pattern::default(), f64::from(rate), rx, tel_tx, None);
                worker.recorder = Some(recorder);
                audio.send(AudioCommand::SetBpm(120.0));
                audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
                worker.drain_commands();
                for _ in 0..lead_in { worker.next_stereo(); }
                assert!(port.request(0, leviathan_dsp::CaptureTap::Bend, beats, CaptureTiming::new(rate, 120.0)));
                audio.send(AudioCommand::ArmCapture);
                worker.drain_commands();
                let mut result = None;
                for _ in 0..crate::capture::MAX_CAPTURE_FRAMES + rate as usize / 2 + 2 {
                    worker.next_stereo();
                    if let Some(done) = port.poll() { result = Some(done); break; }
                }
                let result = result.expect("capture finishes at its beat boundary");
                assert!(matches!(result.outcome, crate::capture::Outcome::Complete(actual) if actual == rate),
                    "{rate} Hz / {beats} beats / {lead_in} lead-in samples must fit exactly");
                assert_eq!(result.frames.len(), crate::capture::MAX_CAPTURE_FRAMES);
                while let Ok(frame) = telemetry.pop() {
                    assert_eq!(frame.capture_timing, CaptureTiming::new(rate, 120.0));
                }
            }
        }
    }

    #[test]
    fn captures_four_beats_in_stereo_then_loads_and_exports_the_same_take() {
        use leviathan_core::rack_routing::{ByteLookup, LaneInput};
        use leviathan_dsp::{default_lane_patches, CaptureTap, MachineKind};

        let mut pattern = Pattern {
            length: 4,
            ..Pattern::default()
        };
        pattern.lanes[0][0] = NoteCell {
            active: true,
            midi: 60,
            velocity: 127,
            ..NoteCell::default()
        };
        let mut lane_mix = LaneMix::default();
        lane_mix.channels[0].0.pan = -1.0;
        let mut project = Project {
            bpm: 120.0,
            master_send: 0.0,
            delay_mode: Default::default(),
            bender_params: Default::default(),
            lane_mix,
            lane_patches: default_lane_patches(),
            patterns: vec![pattern],
            selected_pattern: 0,
            chain: PatternChain::default(),
            samples: Default::default(),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            instruments: Default::default(),
        };
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(8);
        let (mut port, recorder) = Recorder::channel();
        let mut control = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
        worker.recorder = Some(recorder);
        control.send(AudioCommand::ReplaceProject(Arc::new(
            AudioProject::prepare(&project, 3),
        )));
        assert!(port.request(3, CaptureTap::Lane(0), 4, CaptureTiming::new(48_000, 120.0)));
        control.send(AudioCommand::ArmCapture);
        control.send(AudioCommand::SetPlaying {
            playing: true,
            request: 1,
        });
        for frame in 0..=96_000 {
            if frame % 257 == 0 {
                worker.drain_commands();
            }
            worker.next_stereo();
        }
        let result = port.poll().unwrap();
        assert_eq!(result.project, 3);
        assert!(matches!(
            result.outcome,
            crate::capture::Outcome::Complete(48_000)
        ));
        assert_eq!(result.frames.len(), 96_000);
        assert!(result
            .frames
            .iter()
            .any(|frame| frame[0].unsigned_abs() > 1000));
        assert!(result.frames.iter().all(|frame| frame[1] == 0));
        assert!(result.frames[72_000..]
            .iter()
            .any(|frame| frame[0].unsigned_abs() > 1000));

        let take = Take::new(48_000, result.frames).unwrap();
        project.patterns[0].length = 16;
        for lane in [1, 2, 4, 5] {
            project.patterns[0].lanes[lane][0] = project.patterns[0].lanes[0][0];
        }
        for (lane, machine) in [
            (0, MachineKind::VastFunSynth),
            (1, MachineKind::ByteBusR2r),
            (2, MachineKind::OtisTranswave),
            (3, MachineKind::VastFunSynth),
            (4, MachineKind::VarSampler),
            (5, MachineKind::OtisTwin),
        ] {
            project.lane_patches[lane] = LanePatch::for_machine(machine);
        }
        project.instruments.routing.inputs[0] = LaneInput::Capture;
        project.instruments.routing.inputs[2] = LaneInput::Capture;
        project.instruments.routing.inputs[3] = LaneInput::Lane(4);
        project.instruments.routing.inputs[4] = LaneInput::Capture;
        project.instruments.routing.inputs[5] = LaneInput::Capture;
        project.instruments.routing.frame_size = 1024;
        project.instruments.routing.frame_bytebus = true;
        project.instruments.routing.bytebus.enabled = true;
        project.instruments.routing.bytebus.lookup = ByteLookup::Invert;
        project.patterns[0].automation[4].byte_override = true;
        project.instruments.take = Some(take);

        let dir = std::env::temp_dir().join(format!("leviathan-wave7-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("capture.leviathan.json");
        let routing = project.instruments.routing;
        crate::project::save(&path, project).unwrap();
        let project = crate::project::load(&path).unwrap();
        assert_eq!(project.instruments.routing, routing);
        assert_eq!(
            project.instruments.take.as_ref().unwrap().frames.len(),
            96_000
        );
        let live = render_test_project_live(&project, 96_000, 96_000);

        let destination = dir.join("stems");
        ExportJob::start(
            project,
            false,
            ExportRequest {
                settings: ExportSettings {
                    encoding: WavEncoding::Float32,
                    stems: true,
                    tail_seconds: 0.0,
                    ..ExportSettings::default()
                },
                destination: destination.clone(),
            },
        )
        .unwrap()
        .finish()
        .unwrap();
        let master = std::fs::read(destination.join("master.wav")).unwrap();
        let start = master.len() - live.len() * 8;
        assert_eq!(&master[start - 8..start - 4], b"data");
        let read = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().unwrap());
        for (index, frame) in master[start..].chunks_exact(8).enumerate() {
            assert_eq!(
                live[index],
                (read(&frame[..4]), read(&frame[4..])),
                "frame {index}"
            );
        }
        for name in ["0-vast", "1-bbus", "2-otis", "3-vast", "4-smpl", "5-otis2"] {
            let stem = std::fs::read(destination.join(format!("{name}.wav"))).unwrap();
            assert_eq!(stem.len(), master.len());
            assert!(
                stem[start..]
                    .chunks_exact(4)
                    .any(|sample| read(sample).abs() > 0.001),
                "{name}"
            );
            if name == "4-smpl" {
                assert!(stem[start + 72_000 * 8..]
                    .chunks_exact(4)
                    .any(|sample| read(sample).abs() > 0.001));
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saved_fs77_lane_and_step_lock_match_live_and_wav() {
        use leviathan_dsp::{default_lane_patches, MachineKind};

        let directory =
            std::env::temp_dir().join(format!("leviathan-fs77-parity-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("formants.leviathan.json");
        let destination = directory.join("stems");
        let mut pattern = Pattern {
            length: 4,
            rate: PlaybackRate::EightX,
            ..Pattern::default()
        };
        let mut patches = default_lane_patches();
        patches[0] = LanePatch::for_machine(MachineKind::Fs77FormantFm);
        patches[0].params[3] = 0.0;
        patches[0].params[7] = 0.12;
        let note = NoteCell {
            active: true,
            midi: 48,
            velocity: 115,
            gate_fraction: 1.0,
            ..NoteCell::default()
        };
        pattern.lanes[0][0] = note;
        let mut lock = SoundLock {
            machine: 15,
            mask: (1 << 2) | (1 << 3) | (1 << 4) | (1 << 5) | (1 << 7),
            values: patches[0].params,
        };
        lock.values[2] = 0.85;
        lock.values[3] = 1.0;
        lock.values[4] = 0.75;
        lock.values[5] = 0.85;
        lock.values[7] = 0.85;
        let first_lock = lock;
        pattern.lanes[1][1] = NoteCell { lock, ..note };
        // A second vowel and DAC region on the same voice exercises the crossfade.
        lock.values[3] = 0.5;
        lock.values[7] = 0.15;
        pattern.lanes[1][2] = NoteCell { lock, ..note };
        crate::project::save(
            &path,
            Project {
                bpm: 120.0,
                master_send: 0.0,
                delay_mode: Default::default(),
                bender_params: Default::default(),
                lane_mix: LaneMix::default(),
                lane_patches: patches,
                patterns: vec![pattern],
                selected_pattern: 0,
                chain: PatternChain::default(),
                samples: Default::default(),
                sample_regions: Default::default(),
                custom_shader: None,
                voice_calibration: false,
                instruments: Default::default(),
            },
        )
        .unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains(r#""machine":"fs77""#));
        assert!(saved.contains(r#""machine":15"#));
        let project = crate::project::load(&path).unwrap();
        assert_eq!(project.lane_patches, patches);
        assert_eq!(project.patterns[0].lanes[1][1].lock, first_lock);
        assert_eq!(project.patterns[0].lanes[1][2].lock, lock);

        let settings = ExportSettings {
            encoding: WavEncoding::Float32,
            stems: true,
            tail_seconds: 0.01,
            ..ExportSettings::default()
        };
        // Four rows at 8× and 120 BPM are 3,000 frames at 48 kHz.
        let music_frames = 3_000;
        let live = render_test_project_live(&project, music_frames, music_frames + 480);
        ExportJob::start(
            project,
            false,
            ExportRequest {
                destination: destination.clone(),
                settings,
            },
        )
        .unwrap()
        .finish()
        .unwrap();
        let master = std::fs::read(destination.join("master.wav")).unwrap();
        let lane = std::fs::read(destination.join("0-fs77.wav")).unwrap();
        let locked_lane =
            std::fs::read(destination.join(format!("1-{}.wav", patches[1].machine.slug()))).unwrap();
        std::fs::remove_dir_all(directory).unwrap();
        let data_start = master.len() - live.len() * 8;
        assert_eq!(&master[data_start - 8..data_start - 4], b"data");
        let read = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().unwrap());
        for stem in [&lane, &locked_lane] {
            assert_eq!(stem.len(), master.len());
            assert!(stem[data_start..].chunks_exact(4).any(|s| read(s).abs() > 0.01));
        }
        for (n, frame) in master[data_start..].chunks_exact(8).enumerate() {
            assert_eq!(live[n], (read(&frame[..4]), read(&frame[4..])), "frame {n}");
        }
    }

    #[test]
    fn saved_k26_lane_and_step_locks_match_live_and_wav() {
        use leviathan_dsp::{default_lane_patches, MachineKind};

        let directory =
            std::env::temp_dir().join(format!("leviathan-k26-parity-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("k26.leviathan.json");
        let destination = directory.join("stems");
        let mut pattern = Pattern {
            length: 4,
            rate: PlaybackRate::EightX,
            ..Pattern::default()
        };
        let mut patches = default_lane_patches();
        patches[0] = LanePatch::for_machine(MachineKind::VastTriple);
        patches[0].params[1] = 0.85;
        patches[1] = LanePatch::for_machine(MachineKind::VastFunSynth);
        let note = NoteCell {
            active: true,
            midi: 48,
            velocity: 115,
            gate_fraction: 1.0,
            ..NoteCell::default()
        };
        pattern.lanes[0][0] = note;
        let mut lock = SoundLock {
            machine: 16,
            mask: (1 << 1) | (1 << 3) | (1 << 4) | (1 << 7),
            values: LanePatch::for_machine(MachineKind::VastTriple).params,
        };
        lock.values[1] = 0.65;
        lock.values[3] = 0.20;
        let first_lock = lock;
        pattern.lanes[1][1] = NoteCell { lock, ..note };
        lock.values[3] = 0.92;
        lock.values[4] = 0.70;
        lock.values[7] = 0.90;
        pattern.lanes[1][2] = NoteCell { lock, ..note };
        crate::project::save(
            &path,
            Project {
                bpm: 120.0,
                master_send: 0.0,
                delay_mode: Default::default(),
                bender_params: Default::default(),
                lane_mix: LaneMix::default(),
                lane_patches: patches,
                patterns: vec![pattern],
                selected_pattern: 0,
                chain: PatternChain::default(),
                samples: Default::default(),
                sample_regions: Default::default(),
                custom_shader: None,
                voice_calibration: false,
                instruments: Default::default(),
            },
        )
        .unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains(r#""machine":"k26""#));
        assert!(saved.contains(r#""machine":16"#));
        let project = crate::project::load(&path).unwrap();
        assert_eq!(project.lane_patches, patches);
        assert_eq!(project.patterns[0].lanes[1][1].lock, first_lock);
        assert_eq!(project.patterns[0].lanes[1][2].lock, lock);
        let music_frames = 3_000;
        let live = render_test_project_live(&project, music_frames, music_frames + 480);
        ExportJob::start(
            project,
            false,
            ExportRequest {
                destination: destination.clone(),
                settings: ExportSettings {
                    encoding: WavEncoding::Float32,
                    stems: true,
                    tail_seconds: 0.01,
                    ..ExportSettings::default()
                },
            },
        )
        .unwrap()
        .finish()
        .unwrap();
        let master = std::fs::read(destination.join("master.wav")).unwrap();
        let lane = std::fs::read(destination.join("0-k26.wav")).unwrap();
        let locked_lane = std::fs::read(destination.join("1-vast.wav")).unwrap();
        std::fs::remove_dir_all(directory).unwrap();
        let data_start = master.len() - live.len() * 8;
        assert_eq!(&master[data_start - 8..data_start - 4], b"data");
        let read = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().unwrap());
        assert_eq!(lane.len(), master.len());
        assert_eq!(locked_lane.len(), master.len());
        for (stem, first, last) in [
            (&lane, 0, 750),
            (&locked_lane, 750, 1_500),
            (&locked_lane, 1_500, 2_250),
        ] {
            let samples = &stem[data_start + first * 8..data_start + last * 8];
            assert!(samples.chunks_exact(4).any(|s| read(s).abs() > 0.01));
        }
        for (n, frame) in master[data_start..].chunks_exact(8).enumerate() {
            assert_eq!(live[n], (read(&frame[..4]), read(&frame[4..])), "frame {n}");
        }
    }

    fn render_test_project_live(
        project: &Project,
        music_frames: usize,
        frames: usize,
    ) -> Vec<(f32, f32)> {
        render_test_project_live_at(project, 48_000.0, music_frames, frames)
    }

    fn render_test_project_live_at(
        project: &Project,
        rate: f64,
        music_frames: usize,
        frames: usize,
    ) -> Vec<(f32, f32)> {
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), rate, rx, tel_tx, None);
        audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(
            project, 1,
        ))));
        audio.send(AudioCommand::SetPlaying {
            playing: true,
            request: 1,
        });
        worker.drain_commands();
        let mut rendered = Vec::with_capacity(frames);
        for n in 0..frames {
            if n == music_frames {
                audio.send(AudioCommand::SetPlaying {
                    playing: false,
                    request: 2,
                });
                worker.drain_commands();
            }
            rendered.push(worker.next_stereo());
        }
        rendered
    }

    #[test]
    fn process_clips_survive_reload_and_match_chain_export() {
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use leviathan_core::process::{Clip, Mode};
        use leviathan_dsp::patchbay::PatchGraph;
        let mut p = modular_test_project();
        for lane in &mut p.patterns[0].lanes { lane.fill(Default::default()); }
        p.instruments.patch_studio = PatchSettings::from_graph(&PatchGraph::preset_kinetic(), PatchLayoutMode::Off);
        for mode in [Mode::Start, Mode::Freeze, Mode::Resume, Mode::Stop] {
            let mut entry = leviathan_core::ChainOverrides::default();
            entry.processes.kinetic = Some(Clip { node: 1, mode, seed: 22, ..Default::default() });
            assert!(p.chain.push_with_overrides(0, entry));
        }
        let p = crate::project::decode(&crate::project::encode(p).unwrap()).unwrap();
        let export = crate::export::gesture_test_render(&p);
        assert!(export.iter().flatten().any(|v| v.abs() > 0.001));
        let (tx, rx) = rtrb::RingBuffer::new(16);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48000., rx, tel_tx, None);
        audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&p, 1))));
        audio.send(AudioCommand::Launch(LaunchTarget::Chain));
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        worker.drain_commands();
        for (n, [l, r]) in export.into_iter().enumerate() {
            assert_eq!(worker.next_stereo(), (l, r), "process frame {n}");
        }
    }

    #[test]
    fn performance_gesture_capture_matches_original_audio_after_reload_and_chain_export() {
        use crate::gestures::State;
        use leviathan_core::{control::ControlTarget, morph::MorphEntry};
        let mut p = modular_test_project();
        let m = &mut p.instruments.performance_morph;
        m.active_a = 0;
        m.active_b = 1;
        m.snapshots[1].entries.push(MorphEntry {
            target: ControlTarget::Mixer {
                lane: 0,
                parameter: leviathan_dsp::control::MIXER_LEVEL,
            },
            value: 0.15,
            depth: 1.0,
        });
        let (tx, rx) = rtrb::RingBuffer::new(16);
        let (tel_tx, mut tel_rx) = rtrb::RingBuffer::new(32);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48000., rx, tel_tx, None);
        audio.send(AudioCommand::ReplaceProject(Arc::new(
            AudioProject::prepare(&p, 1),
        )));
        audio.send(AudioCommand::SetPlaying {
            playing: true,
            request: 1,
        });
        let ctx = eframe::egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = crate::LeviathanApp::with_audio(&cc, |_, _, _, _, _| Err("Offline".into()));
        app.install_project(p);
        app.take.toggle();
        let mut live = vec![];
        for n in 0..6000 {
            match n {
                3180..=3500 if n % 20 == 0 => {
                    audio.send(AudioCommand::SetMorphValue((n - 3180) as f32 / 320.))
                }
                3700 => audio.send(AudioCommand::SetLaneAudibleMask(0xfe)),
                4020 => audio.send(AudioCommand::SetLaneAudibleMask(0xff)),
                4300 => audio.send(AudioCommand::SetFill(true)),
                4600 => audio.send(AudioCommand::SetMorphPair { a: 1, b: 0 }),
                5200 => audio.send(AudioCommand::SetFill(false)),
                _ => {}
            }
            if n % 20 == 0 {
                worker.begin_block(20, Instant::now());
            }
            let (l, r) = worker.next_stereo();
            live.push([l, r]);
            while let Ok(t) = tel_rx.pop() {
                app.take.observe(t.pass, t.playing, &app.chain);
            }
        }
        app.take.toggle();
        app.commit_take(false);
        assert_eq!(app.chain.as_slice(), &[0, 0]);
        let bytes = crate::project::encode(app.project_snapshot()).unwrap();
        let restored = crate::project::decode(&bytes).unwrap();
        let tracks = &restored.instruments.gestures;
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].len(), 1);
        assert_eq!(
            tracks[1].last().unwrap().state,
            State {
                pair: [1, 0],
                morph: 1.,
                muted: 0,
                fill: false
            }
        );
        assert!(tracks[1]
            .iter()
            .any(|p| p.state.fill && p.state.morph == 1.));
        assert!(tracks[1].iter().any(|p| p.state.muted == 1));
        assert!(live.iter().flatten().any(|x| x.abs() > 0.001));
        let export = crate::export::gesture_test_render(&restored);
        assert_eq!(live.len(), export.len());
        for (n, (a, b)) in live.iter().zip(&export).enumerate() {
            assert_eq!(a, b, "frame {n}");
        }
        audio.send(AudioCommand::ReplaceProject(Arc::new(
            AudioProject::prepare(&restored, 2),
        )));
        audio.send(AudioCommand::Launch(LaunchTarget::Chain));
        audio.send(AudioCommand::SetPlaying {
            playing: true,
            request: 2,
        });
        worker.begin_block(6000, Instant::now());
        for (n, [l, r]) in export.into_iter().enumerate() {
            assert_eq!(worker.next_stereo(), (l, r), "replay {n}");
        }
    }

    fn modular_test_project() -> Project {
        use leviathan_core::rack_routing::LaneInput;
        use leviathan_dsp::MachineKind;

        let mut pattern = Pattern { length: 4, rate: PlaybackRate::EightX, ..Pattern::default() };
        for lane in [0, 3] {
            for row in 0..4 {
                pattern.lanes[lane][row] = NoteCell {
                    active: true, midi: 55 + row as u8, velocity: 110,
                    gate_fraction: 0.75, ..NoteCell::default()
                };
            }
        }
        let mut project = Project {
            bpm: 120.0, master_send: 0.0, delay_mode: Default::default(),
            bender_params: Default::default(), lane_mix: LaneMix::default(),
            lane_patches: leviathan_dsp::default_lane_patches(), patterns: vec![pattern],
            selected_pattern: 0, chain: PatternChain::default(), samples: Default::default(),
            sample_regions: Default::default(), custom_shader: None, voice_calibration: false,
            instruments: Default::default(),
        };
        project.lane_patches[0] = LanePatch::for_machine(MachineKind::OtisTranswave);
        project.lane_patches[3] = LanePatch::for_machine(MachineKind::VastFunSynth);
        project.instruments.routing.inputs[3] = LaneInput::Lane(0);
        project.lane_mix.channels[0].0.pan = -0.6;
        project.lane_mix.channels[3].0.pan = 0.7;
        project
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn patch_delay_matches_live_wav_stems_probes_and_capture_with_tail() {
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use crate::probes::{OfflineProbes, ProbePosition, ProbeRequest, ProbeWindow};
        use leviathan_dsp::patch_delay::{DelayParams, DelayTimeMode};
        use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchSource, ProbeName};
        use std::fs;
        use std::path::Path;

        let mut project = modular_test_project();
        project.patterns[0].length = 48;
        project.patterns[0].lanes[3].fill(NoteCell::default());
        project.instruments.routing.inputs[3] = Default::default();
        project.lane_patches[0] = LanePatch::for_machine(leviathan_dsp::MachineKind::KickDrum);
        let mut graph = PatchGraph { node_count: 2, cable_count: 3, aux_gain: 1.0, ..PatchGraph::default() };
        graph.nodes[0].id = 1;
        graph.nodes[0].module = PatchModule::Delay { params: DelayParams {
            time_mode: DelayTimeMode::Ms, ms: 283.37, tone: 0.5, feedback: 0.65,
            ping_pong: true, ..DelayParams::default()
        }};
        graph.nodes[1].id = 2;
        graph.nodes[1].module = PatchModule::Probe { name: ProbeName::new("Repeats").unwrap() };
        graph.cables[..3].copy_from_slice(&[
            PatchCable { source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 1, port: 0 } },
            PatchCable { source: PatchSource::NodeOut { node_id: 1, port: 0 }, dest: PatchDest::NodeIn { node_id: 2, port: 0 } },
            PatchCable { source: PatchSource::NodeOut { node_id: 2, port: 0 }, dest: PatchDest::MasterAuxReturn },
        ]);
        assert!(graph.compile());
        project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);

        let project_bytes = crate::project::encode(project).unwrap();
        let load = || crate::project::decode(&project_bytes).unwrap();
        let rate = 48_000;
        let tail_seconds = 0.3;
        let music_frames = 36_000;
        let frames = music_frames + 14_400;
        let dir = std::env::temp_dir().join(format!("leviathan-delay-parity-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let request = |name: &str| ProbeRequest { path: dir.join(name), window: ProbeWindow::Pattern };
        let settings = ExportSettings { tail_seconds, encoding: WavEncoding::Float32, ..ExportSettings::default() };

        let wav = dir.join("mix.wav");
        let stems = dir.join("stems");
        crate::export::render_with_probes(load(), settings, Some(wav.clone()), request("wav.json")).unwrap();
        crate::export::render_with_probes(load(), ExportSettings { stems: true, ..settings },
            Some(stems.clone()), request("stems.json")).unwrap();
        crate::export::render_with_probes(load(), settings, None, request("only.json")).unwrap();

        let project = load();
        let read_audio = |path: &Path| -> Vec<[f32; 2]> {
            let bytes = fs::read(path).unwrap();
            let start = bytes.windows(4).position(|chunk| chunk == b"data").unwrap() + 8;
            bytes[start..].chunks_exact(8).map(|frame| [
                f32::from_le_bytes(frame[..4].try_into().unwrap()),
                f32::from_le_bytes(frame[4..].try_into().unwrap()),
            ]).collect()
        };
        let master = read_audio(&wav);
        let stem_master = read_audio(&stems.join("master.wav"));
        let aux = read_audio(&stems.join("aux_return.wav"));
        assert_eq!(master.len(), frames);
        assert_eq!(aux.len(), frames);
        assert_eq!(master, stem_master);
        assert!(aux[music_frames..].iter().flatten().any(|sample| sample.abs() > 0.001));

        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let (mut port, recorder) = Recorder::channel();
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), f64::from(rate), rx, tel_tx, None);
        worker.recorder = Some(recorder);
        audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&project, 1))));
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        assert!(port.request(1, leviathan_dsp::CaptureTap::PatchAux, 1, CaptureTiming::new(rate, 120.0)));
        audio.send(AudioCommand::ArmCapture);
        worker.drain_commands();
        worker.synth.enable_mix_taps(true);
        let mut live_probes = OfflineProbes::new(request("live.json"), &graph, rate).unwrap();
        let mut nodes = [(0, [0.0; 2]); leviathan_dsp::patchbay::MAX_PATCH_NODES];
        for n in 0..frames {
            if n == music_frames {
                audio.send(AudioCommand::SetPlaying { playing: false, request: 2 });
                worker.drain_commands();
            }
            let (left, right) = worker.next_stereo();
            let mix = worker.synth.mix_taps().unwrap();
            assert_eq!([left, right], master[n], "master frame {n}");
            assert_eq!(mix.aux_return, aux[n], "AUX frame {n}");
            let node_count = worker.patch_host.probe_frames(&mut nodes);
            assert_eq!(node_count, 1);
            assert_eq!(nodes[0], (2, aux[n]));
            live_probes.push(ProbePosition {
                song: worker.player.status(),
                local_beat: 0.0,
                pattern_started: n == 0,
                in_tail: n >= music_frames,
            }, mix, &nodes[..node_count]).unwrap();
        }
        live_probes.finish(project.instruments.mixer_eq).unwrap();
        let capture = port.poll().expect("captured one beat from AUX");
        assert!(matches!(capture.outcome, crate::capture::Outcome::Complete(48000)));
        let expected_capture: Vec<_> = aux[..24000].iter()
            .map(|frame| frame.map(|sample| (sample * 32768.0) as i16)).collect();
        assert_eq!(capture.frames, expected_capture);

        let read_probes = |name| -> serde_json::Value {
            serde_json::from_slice(&fs::read(dir.join(name)).unwrap()).unwrap()
        };
        let only = read_probes("only.json");
        assert_eq!(only, read_probes("wav.json"));
        assert_eq!(only, read_probes("stems.json"));
        assert_eq!(only["taps"], read_probes("live.json")["taps"]);
        fs::remove_dir_all(dir).unwrap();
    }

    fn cz5000_test_project() -> Project {
        use leviathan_dsp::{cz_env::{CzPreset, CzTonePatch}, mn3209_chorus::ChorusPreset};
        let mut project = modular_test_project();
        project.instruments.routing = Default::default();
        project.instruments.note_gates.enabled = true;
        project.lane_mix = LaneMix::default();
        for lane in 0..NUM_LANES {
            project.lane_patches[lane] = LanePatch::for_machine(leviathan_dsp::MachineKind::CzPhaseDist);
            for row in 0..4 {
                project.patterns[0].lanes[lane][row] = NoteCell {
                    active: lane < 2, midi: 48 + ((lane % 2) * 12 + row * 2) as u8,
                    velocity: 100 + row as u8 * 5, gate_fraction: 0.8,
                    ..Default::default()
                };
            }
        }
        project.instruments.cz.chip_lanes = 1;
        project.instruments.cz.tones[0] = Some(CzTonePatch::preset(CzPreset::ElectricPiano8Stage).into());
        project.instruments.cz.extensions[0] = crate::cz5000_ui::StoredLane {
            enabled: true, tone_mix: true, macro_depth: 0.625,
            tone_b: Some(CzTonePatch::preset(CzPreset::BrassEnsemble).into()),
            tone_b_detune_cents: 9.0, tone_b_mix: 0.375,
            chorus: crate::cz5000_ui::StoredChorus(ChorusPreset::WarmStringEnsemble.params()),
        };
        project
    }

    #[test]
    fn cz5000_audio_commands_apply_atomically_and_project_replace_clears_state() {
        let mut project = cz5000_test_project();
        let settings = project.instruments.cz;
        let frames = 4096;
        let expected = render_test_project_live(&project, frames, frames);
        assert!(expected.iter().any(|(l, r)| l.abs().max(r.abs()) > 0.00001));
        project.instruments.cz.extensions = [Default::default(); NUM_LANES];
        let legacy = render_test_project_live(&project, frames, frames);
        assert_ne!(expected, legacy, "enabled full Tone B and chorus must affect CZ audio");
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
        audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&project, 1))));
        audio.send(AudioCommand::SetCz(settings));
        let mut invalid = settings;
        invalid.extensions[0].tone_b_mix = f32::NAN;
        invalid.chip_lanes = 0;
        invalid.tones[0] = None;
        audio.send(AudioCommand::SetCz(invalid));
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        worker.drain_commands();
        let actual: Vec<_> = (0..frames).map(|_| worker.next_stereo()).collect();
        assert_eq!(actual, expected);
        // Installing an older project after the layered one removes both its
        // configuration and its held Tone B / chorus history.
        audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&project, 2))));
        audio.send(AudioCommand::SetPlaying { playing: true, request: 2 });
        worker.drain_commands();
        let actual: Vec<_> = (0..frames).map(|_| worker.next_stereo()).collect();
        assert_eq!(actual, legacy);
        // Disabled extension fields must not change legacy audio, even if a
        // retained draft contains a different B program and a noisy chorus.
        project.instruments.cz = settings;
        project.instruments.cz.extensions[0].enabled = false;
        project.instruments.cz.extensions[0].chorus.0 =
            leviathan_dsp::mn3209_chorus::ChorusPreset::NoisyVintageBbd.params();
        assert_eq!(render_test_project_live(&project, frames, frames), legacy);
    }

    #[test]
    fn cz5000_midi_start_matches_reset_for_direct_and_clock_followed_paths() {
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use leviathan_dsp::{cz5000::Cz5000PlayMode, mn3209_chorus::ChorusPreset};
        use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchSource};
        let mut project = cz5000_test_project();
        project.lane_mix.mute_mask = 1 << 1;
        let mut graph = PatchGraph::default();
        graph.node_count = 2;
        graph.nodes[0].id = 77;
        graph.nodes[0].module = PatchModule::Cz5000 {
            tone_a: Default::default(), tone_b: Default::default(),
            perf: leviathan_dsp::cz5000::Cz5000PerfRegs {
                mode: Cz5000PlayMode::Multi8Polyrhythm,
                chorus: ChorusPreset::CzSliderHalf.params(), ..Default::default()
            },
        };
        graph.nodes[1].id = 78;
        graph.nodes[1].module = PatchModule::Mn3209Chorus { params: ChorusPreset::WarmStringEnsemble.params() };
        let cables = [
            PatchCable { source: PatchSource::LaneGate(1), dest: PatchDest::NodeIn { node_id: 77, port: 0 } },
            PatchCable { source: PatchSource::LanePitch(1), dest: PatchDest::NodeIn { node_id: 77, port: 1 } },
            PatchCable { source: PatchSource::NodeOut { node_id: 77, port: 0 }, dest: PatchDest::NodeIn { node_id: 78, port: 0 } },
            PatchCable { source: PatchSource::NodeOut { node_id: 78, port: 0 }, dest: PatchDest::MasterAuxReturn },
        ];
        graph.cable_count = cables.len() as u8;
        graph.cables[..cables.len()].copy_from_slice(&cables);
        assert!(graph.compile());
        project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
        let render = |follow: Option<bool>| {
            let (tx, rx) = rtrb::RingBuffer::new(8);
            let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
            let mut audio = AudioControl::new(tx);
            let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
            audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&project, 1))));
            audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
            worker.drain_commands();
            for _ in 0..1024 { worker.next_stereo(); }
            match follow {
                None => {
                    audio.send(AudioCommand::Reset);
                    audio.send(AudioCommand::SetPlaying { playing: true, request: 2 });
                    worker.drain_commands();
                }
                Some(clock_follow) => {
                    audio.send(AudioCommand::SetMidiClockFollow(clock_follow));
                    worker.drain_commands();
                    if clock_follow { worker.handle_midi(MidiEvent::Clock); }
                    worker.handle_midi(MidiEvent::Start);
                    if clock_follow {
                        assert!(!worker.player.evaluator.playing);
                        assert_eq!(worker.clock.armed, Some(MidiEvent::Start));
                        worker.handle_midi(MidiEvent::Clock);
                    }
                    assert!(worker.player.evaluator.playing);
                }
            }
            (0..1500).map(|_| worker.next_stereo()).collect::<Vec<_>>()
        };
        let reset = render(None);
        assert!(reset.iter().any(|(l, r)| l.abs().max(r.abs()) > 0.00001));
        assert_eq!(render(Some(false)), reset, "direct MIDI Start must clear CZ and chorus histories");
        assert_eq!(render(Some(true)), reset, "clock-followed MIDI Start must clear CZ and chorus histories on the downbeat");
    }

    #[test]
    fn cz5000_tracker_node_and_bbd_match_live_wav_and_stems_after_reload() {
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use crate::wav::WavEncoding;
        use leviathan_core::control::RunMode;
        use leviathan_dsp::{cz5000::{Cz5000PerfRegs, Cz5000PlayMode}, cz_env::{CzPreset, CzTonePatch}};
        use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchNodeDef, PatchSource};
        let mut project = cz5000_test_project();
        project.lane_mix.mute_mask = 1 << 1;
        let mut graph = PatchGraph::default();
        graph.node_count = 2;
        graph.nodes[0] = PatchNodeDef {
            id: 77, pos: [0.0, 0.0], bypassed: false, run_mode: RunMode::Free,
            module: PatchModule::Cz5000 {
                tone_a: CzTonePatch::preset(CzPreset::ElectricPiano8Stage),
                tone_b: CzTonePatch::preset(CzPreset::StepArpWaveSeq),
                perf: Cz5000PerfRegs { mode: Cz5000PlayMode::ToneMix4Stack,
                    tone_b_detune_cents: -8.0, chip_pan_spread: 0.6,
                    ..Default::default() },
            },
        };
        graph.nodes[1] = PatchNodeDef {
            id: 78, pos: [250.0, 0.0], bypassed: false, run_mode: RunMode::Free,
            module: PatchModule::Mn3209Chorus { params: crate::cz5000_ui::audible_chorus() },
        };
        let cables = [
            PatchCable { source: PatchSource::LaneGate(1), dest: PatchDest::NodeIn { node_id: 77, port: 0 } },
            PatchCable { source: PatchSource::LanePitch(1), dest: PatchDest::NodeIn { node_id: 77, port: 1 } },
            PatchCable { source: PatchSource::TrackerByteBus, dest: PatchDest::NodeIn { node_id: 77, port: 5 } },
            PatchCable { source: PatchSource::NodeOut { node_id: 77, port: 0 }, dest: PatchDest::NodeIn { node_id: 78, port: 0 } },
            PatchCable { source: PatchSource::NodeOut { node_id: 78, port: 0 }, dest: PatchDest::LaneAudioReturn(3) },
            PatchCable { source: PatchSource::NodeOut { node_id: 78, port: 1 }, dest: PatchDest::LaneAudioReturn(4) },
            PatchCable { source: PatchSource::NodeOut { node_id: 77, port: 1 }, dest: PatchDest::LaneAudioReturn(5) },
        ];
        graph.cable_count = cables.len() as u8;
        graph.cables[..cables.len()].copy_from_slice(&cables);
        assert!(graph.compile());
        project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
        let encoded = crate::project::encode(project).unwrap();
        let project = crate::project::decode(&encoded).unwrap();
        let directory = std::env::temp_dir().join(format!("leviathan-cz5000-native-parity-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let read = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().unwrap());
        for rate in crate::export::SAMPLE_RATES {
            let destination = directory.join(rate.to_string());
            ExportJob::start(crate::project::decode(&encoded).unwrap(), false, ExportRequest {
                destination: destination.clone(),
                settings: ExportSettings { sample_rate: rate, encoding: WavEncoding::Float32, stems: true,
                    tail_seconds: 0.02, ..Default::default() },
            }).unwrap().finish().unwrap();
            let master = std::fs::read(destination.join("master.wav")).unwrap();
            let data = master.windows(4).position(|bytes| bytes == b"data").unwrap() + 8;
            let frames = (master.len() - data) / 8;
            let music_frames = frames - (0.02 * f64::from(rate)).round() as usize;
            let live = render_test_project_live_at(&project, f64::from(rate), music_frames, frames);
            for (index, frame) in master[data..].chunks_exact(8).enumerate() {
                assert_eq!((read(&frame[..4]), read(&frame[4..])), live[index], "{rate} Hz frame {index}");
            }
            for lane in [0, 3, 4, 5] {
                let stem = std::fs::read_dir(&destination).unwrap().map(|entry| entry.unwrap().path())
                    .find(|path| path.file_name().unwrap().to_string_lossy().starts_with(&format!("{lane}-"))).unwrap();
                let bytes = std::fs::read(stem).unwrap();
                assert_eq!(bytes.len(), master.len());
                assert!(bytes[data..].chunks_exact(4).any(|bytes| read(bytes).abs() > 0.00001), "{rate} Hz lane {lane} must render CZ/chorus audio");
            }
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn esq1_test_project() -> Project {
        let mut project = modular_test_project();
        project.instruments.routing = Default::default();
        project.instruments.note_gates.enabled = true;
        project.lane_mix = LaneMix::default();
        for lane in 0..NUM_LANES {
            project.lane_patches[lane] = LanePatch::for_machine(leviathan_dsp::MachineKind::Esq1Hybrid);
            for row in 0..4 {
                project.patterns[0].lanes[lane][row] = NoteCell {
                    active: lane < 2, midi: 48 + ((lane % 2) * 12 + row * 2) as u8,
                    velocity: 100 + row as u8 * 5, gate_fraction: 0.8,
                    ..Default::default()
                };
            }
        }
        project.instruments.esq1.patch = leviathan_dsp::esq1::Esq1Preset::ALL[3].patch();
        project.instruments.esq1.macro_depth = 0.625;
        project.instruments.esq1.performance = [0.25, 0.5, 0.75];
        project
    }

    #[test]
    fn disorder_saved_score_matches_live_wav_stems_and_callback_sizes() {
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use leviathan_core::control::{ControlCell, ControlOp, ControlTarget, RunMode};
        use leviathan_dsp::disorder_resonator::{DisorderParams, Topology};
        use leviathan_dsp::patchbay::{LaneReturnMode, PatchCable, PatchDest, PatchGraph, PatchModule, PatchSource};
        use std::path::Path;

        let make = |spread| {
            let mut project = modular_test_project();
            project.instruments.routing = Default::default();
            project.instruments.note_gates.enabled = true;
            project.lane_mix = LaneMix::default();
            project.patterns[0] = Pattern { length: 4, rate: PlaybackRate::FourX, ..Default::default() };
            for row in 0..4 {
                project.patterns[0].lanes[0][row] = NoteCell {
                    active: true, midi: 60 + (row * 3) as u8,
                    velocity: 80 + (row * 12) as u8,
                    gate_fraction: 1.0, retrig: if row == 1 { 2 } else { 1 },
                    ..Default::default()
                };
            }
            let mut graph = PatchGraph::preset_disorder_resonator();
            graph.nodes[0].run_mode = RunMode::Free;
            graph.nodes[0].module = PatchModule::DisorderResonator {
                base_hz: 261.625_58,
                params: DisorderParams {
                    topology: Topology::Ring, seed: 0x1370_0246,
                    coupling: 0.75, disorder: 0.45, decay_s: 0.7,
                    excite_position: 0.21, excite_width: 0.1,
                    pickup_position: 0.35, pickup_spread: spread,
                    input_gain: 0.0, strike_level: 0.8,
                },
            };
            // Lane 1 supplies only note events. A silent VCA return explicitly
            // removes its native oscillator, so every audible sample must come
            // from the disordered node on lane 4, including its stereo image.
            graph.nodes[1] = graph.nodes[0];
            graph.nodes[1].id = 73;
            graph.nodes[1].module = PatchModule::Vca { gain_db: 0.0, exponential: false };
            graph.nodes[1].pos = [500.0, 150.0];
            graph.node_count = 2;
            graph.cables[4] = PatchCable {
                source: PatchSource::NodeOut { node_id: 73, port: 0 },
                dest: PatchDest::LaneAudioReturn(0),
            };
            graph.cable_count = 5;
            graph.lane_return_modes[0] = LaneReturnMode::Replace;
            assert!(graph.compile());
            project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
            let control = &mut project.patterns[0].controls.lanes[0];
            control.enabled = true;
            control.target = ControlTarget::Patch { node: 1, parameter: 0xE02 };
            control.cells[0] = ControlCell { op: ControlOp::Set, value: 0.15, ..Default::default() };
            control.cells[1] = ControlCell { op: ControlOp::Ramp, value: 0.7, beats: 0.125, ..Default::default() };
            project
        };

        fn start(project: &Project, rate: u32) -> (AudioControl, RtAudioWorker) {
            let (tx, rx) = rtrb::RingBuffer::new(8);
            let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
            let mut audio = AudioControl::new(tx);
            let mut worker = RtAudioWorker::new(&Pattern::default(), f64::from(rate), rx, tel_tx, None);
            audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(project, 1))));
            audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
            worker.drain_commands();
            worker.synth.enable_mix_taps(true);
            (audio, worker)
        }

        fn read_float_stereo(path: &Path) -> Vec<[f32; 2]> {
            let bytes = std::fs::read(path).unwrap();
            let start = bytes.windows(4).position(|chunk| chunk == b"data").unwrap() + 8;
            assert_eq!((bytes.len() - start) % 8, 0);
            bytes[start..].chunks_exact(8).map(|frame| [
                f32::from_le_bytes(frame[..4].try_into().unwrap()),
                f32::from_le_bytes(frame[4..].try_into().unwrap()),
            ]).collect()
        }

        let directory = std::env::temp_dir().join(format!("leviathan-disorder-native-parity-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let project_path = directory.join("disorder.leviathan.json");
        crate::project::save(&project_path, make(0.5)).unwrap();
        let project = crate::project::load(&project_path).unwrap();
        assert_eq!(project.instruments.patch_studio, make(0.5).instruments.patch_studio);
        assert_eq!(project.patterns[0].controls, make(0.5).patterns[0].controls);

        for rate in crate::export::SAMPLE_RATES {
            let destination = directory.join(rate.to_string());
            let tail_seconds = 0.04;
            ExportJob::start(crate::project::load(&project_path).unwrap(), false, ExportRequest {
                destination: destination.clone(),
                settings: ExportSettings { sample_rate: rate, encoding: WavEncoding::Float32,
                    stems: true, tail_seconds, ..Default::default() },
            }).unwrap().finish().unwrap();
            let master = read_float_stereo(&destination.join("master.wav"));
            let frames = master.len();
            let music_frames = frames - (tail_seconds * f64::from(rate)).round() as usize;
            let stem_path = std::fs::read_dir(&destination).unwrap().map(|entry| entry.unwrap().path())
                .find(|path| path.file_name().unwrap().to_string_lossy().starts_with("3-")).unwrap();
            let stem = read_float_stereo(&stem_path);
            assert_eq!(stem.len(), frames);
            assert!(stem.iter().all(|pair| pair.iter().all(|sample| sample.is_finite())));
            let channel_energy: [f64; 2] = core::array::from_fn(|channel| {
                stem.iter().map(|frame| f64::from(frame[channel]).powi(2)).sum()
            });
            let difference: f64 = stem.iter().map(|frame| f64::from(frame[0] - frame[1]).powi(2)).sum();
            assert!(channel_energy.iter().all(|energy| *energy > 1e-5), "{rate} Hz must contain both pickups: {channel_energy:?}");
            assert!(difference > 1e-5, "{rate} Hz separated pickups must retain distinct stereo audio");
            assert!(stem[music_frames..].iter().flatten().any(|sample| sample.abs() > 1e-5),
                "{rate} Hz Free-mode body must ring into the export tail");

            let before_reload = render_test_project_live_at(&make(0.5), f64::from(rate), music_frames, frames);
            let (mut audio, mut worker) = start(&project, rate);
            for frame in 0..frames {
                if frame == music_frames {
                    audio.send(AudioCommand::SetPlaying { playing: false, request: 2 });
                    worker.drain_commands();
                }
                let live = worker.next_stereo();
                assert_eq!(live, before_reload[frame], "save/reload: {rate} Hz frame {frame}");
                assert_eq!([live.0, live.1], master[frame], "native master: {rate} Hz frame {frame}");
                let taps = worker.synth.mix_taps().unwrap();
                // All sends are zero, so the exported lane's independent delay
                // adds nothing: it must equal the live post-fader stereo tap.
                assert_eq!(taps.lanes[3], stem[frame], "native stem: {rate} Hz frame {frame}");
                assert_eq!(taps.lanes[0], [0.0; 2], "trigger lane must have no native oscillator leak");
            }

            if rate == 48_000 {
                // Exercise the actual callback entry path and split the stop
                // command at the same audio sample for three host block sizes.
                for block in [1, 127, 1024] {
                    let (mut audio, mut worker) = start(&project, rate);
                    let mut output = vec![0.0_f32; block * 2];
                    let mut cursor = 0;
                    while cursor < frames {
                        if cursor == music_frames {
                            audio.send(AudioCommand::SetPlaying { playing: false, request: 2 });
                        }
                        let boundary = if cursor < music_frames { music_frames } else { frames };
                        let count = block.min(boundary - cursor);
                        worker.render_output(&mut output[..count * 2], 2, false, |sample| sample, 0.0);
                        for (offset, pair) in output[..count * 2].chunks_exact(2).enumerate() {
                            assert_eq!([pair[0], pair[1]], master[cursor + offset],
                                "callback {block}, frame {}", cursor + offset);
                        }
                        cursor += count;
                    }
                }
                let centred = render_test_project_live_at(&make(0.0), f64::from(rate), music_frames, frames);
                assert!(centred.iter().any(|pair| pair.0.abs() > 1e-5));
                assert!(centred.iter().all(|pair| pair.0 == pair.1),
                    "coincident pickups must preserve equal channels through the centered mixer");
                assert_ne!(centred, before_reload, "the explicit pickup spacing must affect the saved sound");
            }
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn esq1_audio_command_matches_project_install_and_ignores_invalid_settings() {
        let mut project = esq1_test_project();
        project.instruments.esq1.patch.filt.pan = 0;
        project.instruments.esq1.patch.filt.pan_mod_amt = 0;
        project.instruments.esq1.macro_depth = 0.0;
        let settings = project.instruments.esq1;
        let frames = 4096;
        let expected = render_test_project_live(&project, frames, frames);
        assert!(expected.iter().any(|(l, r)| l.abs().max(r.abs()) > 0.00001));
        project.instruments.esq1 = Default::default();
        let unchanged = render_test_project_live(&project, frames, frames);
        assert_ne!(expected, unchanged, "authored patch must affect audio");
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
        audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&project, 1))));
        audio.send(AudioCommand::SetEsq1(settings));
        let mut invalid = settings;
        invalid.performance[0] = f32::NAN;
        audio.send(AudioCommand::SetEsq1(invalid));
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        worker.drain_commands();
        let actual: Vec<_> = (0..frames).map(|_| worker.next_stereo()).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn esq1_tracker_and_polyphonic_node_match_live_wav_and_stems_after_reload() {
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use crate::wav::WavEncoding;
        use leviathan_core::control::RunMode;
        use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchNodeDef, PatchSource};
        let mut project = esq1_test_project();
        project.lane_mix.mute_mask = 1 << 1;
        let mut graph = PatchGraph::default();
        graph.node_count = 1;
        graph.nodes[0] = PatchNodeDef {
            id: 77, pos: [0.0, 0.0], bypassed: false, run_mode: RunMode::Free,
            module: PatchModule::Esq1Voice {
                patch: leviathan_dsp::esq1::Esq1Preset::ALL[1].patch(),
                wave_scan_mode: false, bytebus_modes: true, performance: [0.1, 0.2, 0.3],
            },
        };
        let cables = [
            PatchCable { source: PatchSource::LaneGate(1), dest: PatchDest::NodeIn { node_id: 77, port: 1 } },
            PatchCable { source: PatchSource::LanePitch(1), dest: PatchDest::NodeIn { node_id: 77, port: 2 } },
            PatchCable { source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 77, port: 0 } },
            PatchCable { source: PatchSource::TrackerByteBus, dest: PatchDest::NodeIn { node_id: 77, port: 5 } },
            PatchCable { source: PatchSource::NodeOut { node_id: 77, port: 0 }, dest: PatchDest::LaneAudioReturn(3) },
            PatchCable { source: PatchSource::NodeOut { node_id: 77, port: 1 }, dest: PatchDest::LaneAudioReturn(4) },
        ];
        graph.cable_count = cables.len() as u8;
        graph.cables[..cables.len()].copy_from_slice(&cables);
        project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
        let encoded = crate::project::encode(project).unwrap();
        let project = crate::project::decode(&encoded).unwrap();
        let directory = std::env::temp_dir().join(format!("leviathan-esq1-native-parity-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let read = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().unwrap());
        for rate in crate::export::SAMPLE_RATES {
            let destination = directory.join(rate.to_string());
            ExportJob::start(crate::project::decode(&encoded).unwrap(), false, ExportRequest {
                destination: destination.clone(),
                settings: ExportSettings { sample_rate: rate, encoding: WavEncoding::Float32, stems: true,
                    tail_seconds: 0.02, ..Default::default() },
            }).unwrap().finish().unwrap();
            let master = std::fs::read(destination.join("master.wav")).unwrap();
            let data = master.windows(4).position(|bytes| bytes == b"data").unwrap() + 8;
            let frames = (master.len() - data) / 8;
            let music_frames = frames - (0.02 * f64::from(rate)).round() as usize;
            let live = render_test_project_live_at(&project, f64::from(rate), music_frames, frames);
            for (index, frame) in master[data..].chunks_exact(8).enumerate() {
                assert_eq!((read(&frame[..4]), read(&frame[4..])), live[index], "{rate} Hz frame {index}");
            }
            for lane in [0, 3, 4] {
                let stem = std::fs::read_dir(&destination).unwrap().map(|entry| entry.unwrap().path())
                    .find(|path| path.file_name().unwrap().to_string_lossy().starts_with(&format!("{lane}-"))).unwrap();
                let bytes = std::fs::read(stem).unwrap();
                assert_eq!(bytes.len(), master.len());
                assert!(bytes[data..].chunks_exact(4).any(|bytes| read(bytes).abs() > 0.00001), "{rate} Hz lane {lane} must render ESQ1 audio");
            }
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn droid_memory_commands_hold_clear_and_replace_at_callback_boundary() {
        use crate::droid_memory_host::{Mode, Settings, Source};
        let mut project = modular_test_project();
        project.instruments.routing = Default::default();
        project.lane_patches[0] = LanePatch::for_machine(leviathan_dsp::MachineKind::DroidFm);
        let (tx, rx) = rtrb::RingBuffer::new(16);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 8_000.0, rx, tel_tx, None);
        audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&project, 1))));
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        worker.drain_commands();
        for _ in 0..128 { worker.next_stereo(); }
        assert_eq!(worker.droid_memory.durations(), [0.0; NUM_LANES]);
        let mut settings = Settings::default();
        for bank in [2, 4] {
            settings.banks[bank].mode = Mode::Record;
            settings.banks[bank].source = Source::Lane(0);
        }
        audio.send(AudioCommand::SetDroidMemory(settings.runtime()));
        assert_eq!(worker.droid_memory.durations(), [0.0; NUM_LANES]);
        worker.drain_commands();
        for _ in 0..256 { worker.next_stereo(); }
        let captured = worker.droid_memory.durations();
        assert_eq!(captured[2], 256.0 / 8_000.0);
        assert_eq!(captured[4], captured[2]);
        audio.send(AudioCommand::SetDroidMemory(Settings::default().runtime()));
        audio.send(AudioCommand::SetPlaying { playing: false, request: 2 });
        audio.send(AudioCommand::Reset);
        worker.drain_commands();
        for _ in 0..256 { worker.next_stereo(); }
        assert_eq!(worker.droid_memory.durations(), captured);
        audio.send(AudioCommand::ClearDroidMemory(2));
        assert_eq!(worker.droid_memory.durations(), captured);
        worker.drain_commands();
        assert_eq!(worker.droid_memory.durations()[2], 0.0);
        assert_eq!(worker.droid_memory.durations()[4], captured[4]);
        project.instruments.droid_memory.banks[5].mode = Mode::Record;
        audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&project, 2))));
        worker.drain_commands();
        assert_eq!(worker.droid_memory.durations(), [0.0; NUM_LANES]);
        worker.next_stereo();
        assert_eq!(worker.droid_memory.durations()[5], 1.0 / 8_000.0);
        assert_eq!(worker.droid_memory.durations()[4], 0.0);
    }

    #[test]
    fn droid_memory_tracker_and_graph_match_live_wav_and_stems_after_reload() {
        use crate::droid_memory_host::{Bank, Mode, Source};
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use crate::wav::WavEncoding;
        use leviathan_core::control::RunMode;
        use leviathan_dsp::{droid_graph, MachineKind};
        use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchNodeDef, PatchSource};
        let mut project = modular_test_project();
        project.instruments.routing = Default::default();
        project.instruments.note_gates.enabled = true;
        project.lane_mix = LaneMix::default();
        project.lane_mix.mute_mask = 1;
        for (lane, machine) in [(0, MachineKind::DroidFm), (1, MachineKind::DroidGranular), (2, MachineKind::DroidImprint)] {
            project.lane_patches[lane] = LanePatch::for_machine(machine);
        }
        project.lane_mix.channels[1].0.pan = -0.4;
        project.lane_mix.channels[2].0.pan = 0.5;
        for lane in 0..NUM_LANES {
            for row in 0..4 {
                project.patterns[0].lanes[lane][row] = NoteCell {
                    active: lane < 3, midi: 60 + row as u8, velocity: 110,
                    gate_fraction: 0.9, ..Default::default()
                };
            }
        }
        project.instruments.droid_memory.banks[0].mode = Mode::Record;
        project.instruments.droid_memory.banks[1] = Bank {
            mode: Mode::Overdub, source: Source::PatchAux, retention: 0.7,
        };
        let mut graph = PatchGraph::default();
        graph.node_count = 2;
        for (index, source) in [droid_graph::Source::Granular, droid_graph::Source::Imprint].into_iter().enumerate() {
            graph.nodes[index] = PatchNodeDef {
                id: 10 + index as u16, pos: [index as f32 * 100.0, 0.0], bypassed: false, run_mode: RunMode::Free,
                module: PatchModule::DroidGraph { params: droid_graph::Params {
                    source, memory_bank: index as u8, reverse: index == 0, ..Default::default()
                } },
            };
        }
        let cables = [
            PatchCable { source: PatchSource::LaneGate(1), dest: PatchDest::NodeIn { node_id: 10, port: 1 } },
            PatchCable { source: PatchSource::LaneGate(2), dest: PatchDest::NodeIn { node_id: 11, port: 1 } },
            PatchCable { source: PatchSource::LanePitch(1), dest: PatchDest::NodeIn { node_id: 10, port: 0 } },
            PatchCable { source: PatchSource::LanePitch(2), dest: PatchDest::NodeIn { node_id: 11, port: 0 } },
            PatchCable { source: PatchSource::NodeOut { node_id: 10, port: 0 }, dest: PatchDest::MasterAuxReturn },
            PatchCable { source: PatchSource::NodeOut { node_id: 11, port: 0 }, dest: PatchDest::LaneAudioReturn(4) },
        ];
        graph.cable_count = cables.len() as u8;
        graph.cables[..cables.len()].copy_from_slice(&cables);
        project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
        let encoded = crate::project::encode(project).unwrap();
        let project = crate::project::decode(&encoded).unwrap();
        let directory = std::env::temp_dir().join(format!("leviathan-droid-memory-parity-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let read = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().unwrap());
        for rate in crate::export::SAMPLE_RATES {
            let destination = directory.join(rate.to_string());
            ExportJob::start(crate::project::decode(&encoded).unwrap(), false, ExportRequest {
                destination: destination.clone(),
                settings: ExportSettings { sample_rate: rate, encoding: WavEncoding::Float32, stems: true,
                    tail_seconds: 0.02, ..Default::default() },
            }).unwrap().finish().unwrap();
            let master = std::fs::read(destination.join("master.wav")).unwrap();
            let data = master.windows(4).position(|bytes| bytes == b"data").unwrap() + 8;
            let frames = (master.len() - data) / 8;
            let music_frames = frames - (0.02 * f64::from(rate)).round() as usize;
            let live = render_test_project_live_at(&project, f64::from(rate), music_frames, frames);
            for (index, frame) in master[data..].chunks_exact(8).enumerate() {
                assert_eq!((read(&frame[..4]), read(&frame[4..])), live[index], "{rate} Hz frame {index}");
            }
            for lane in [1, 2, 4] {
                let stem = std::fs::read_dir(&destination).unwrap().map(|entry| entry.unwrap().path())
                    .find(|path| path.file_name().unwrap().to_string_lossy().starts_with(&format!("{lane}-"))).unwrap();
                let bytes = std::fs::read(stem).unwrap();
                assert_eq!(bytes.len(), master.len());
                assert!(bytes[data..].chunks_exact(4).any(|bytes| read(bytes).abs() > 0.00001), "{rate} Hz lane {lane} must render memory audio");
            }
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn disabled_and_identity_graphs_preserve_legacy_routed_audio_exactly() {
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchSource};

        let mut project = modular_test_project();
        let baseline = render_test_project_live(&project, 3000, 3480);
        assert!(baseline.iter().any(|&(l, r)| l.abs() + r.abs() > 0.01));
        let mut graph = PatchGraph::preset_genesis_1996_crt();
        graph.enabled = false;
        project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
        assert_eq!(baseline, render_test_project_live(&project, 3000, 3480));

        graph = PatchGraph::default();
        graph.cable_count = 1;
        graph.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(0), dest: PatchDest::LaneAudioReturn(0),
        };
        project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
        assert_eq!(baseline, render_test_project_live(&project, 3000, 3480));
    }

    #[test]
    fn modular_live_wav_and_stems_agree_without_changing_legacy_source_taps() {
        use crate::export::{ExportJob, ExportRequest, ExportSettings};
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use crate::wav::WavEncoding;
        use leviathan_dsp::dac::ConverterProfile;
        use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchSource};

        let directory = std::env::temp_dir().join(format!("leviathan-modular-parity-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let mut graph = PatchGraph::default();
        graph.node_count = 1;
        graph.nodes[0].id = 1;
        graph.nodes[0].module = PatchModule::DacStage {
            profile: ConverterProfile::LinearSigned { bits: 8 }, clock_hold: 1.0, drive: 2.0,
        };
        graph.aux_gain = 0.25;
        graph.cable_count = 3;
        graph.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 1, port: 0 },
        };
        graph.cables[1] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 }, dest: PatchDest::LaneAudioReturn(0),
        };
        graph.cables[2] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 }, dest: PatchDest::MasterAuxReturn,
        };
        assert!(graph.compile());
        let mut baseline_source_stem = Vec::new();
        let mut baseline_return_stem = Vec::new();
        for active in [false, true] {
            let mut project = modular_test_project();
            graph.enabled = active;
            project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
            // Exercise persistence as well as direct UI edits.
            project = crate::project::decode(&crate::project::encode(project).unwrap()).unwrap();
            let live = render_test_project_live(&project, 3000, 3480);
            let destination = directory.join(if active { "enabled" } else { "disabled" });
            ExportJob::start(project, false, ExportRequest {
                settings: ExportSettings {
                    tail_seconds: 0.01, stems: true, encoding: WavEncoding::Float32,
                    ..ExportSettings::default()
                },
                destination: destination.clone(),
            }).unwrap().finish().unwrap();
            let master = std::fs::read(destination.join("master.wav")).unwrap();
            let start = master.len() - live.len() * 8;
            assert_eq!(&master[start - 8..start - 4], b"data");
            for (frame, expected) in master[start..].chunks_exact(8).zip(live) {
                let left = f32::from_le_bytes(frame[..4].try_into().unwrap());
                let right = f32::from_le_bytes(frame[4..].try_into().unwrap());
                assert_eq!((left, right), expected, "active={active}");
            }
            let stem = |lane: usize| {
                let name = std::fs::read_dir(&destination).unwrap().map(|entry| entry.unwrap().path())
                    .find(|path| path.file_name().unwrap().to_string_lossy().starts_with(&format!("{lane}-"))).unwrap();
                std::fs::read(name).unwrap()
            };
            if active {
                // Legacy lane 3 reads lane 0 before the graph replaces lane 0's stream.
                assert_eq!(baseline_source_stem, stem(3));
                assert_ne!(baseline_return_stem, stem(0));
            } else {
                baseline_source_stem = stem(3);
                baseline_return_stem = stem(0);
            }
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn seance_feedback_live_wav_and_stems_match_at_supported_rates_after_reload() {
        use crate::export::{ExportJob, ExportRequest, ExportSettings};
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use crate::wav::WavEncoding;
        use leviathan_dsp::patchbay::{
            PatchCable, PatchDest, PatchGraph, PatchModule, PatchSource, SeanceSlotConfig,
        };
        use leviathan_dsp::seance::{CrossMode, FftSize};

        let directory = std::env::temp_dir()
            .join(format!("leviathan-seance-parity-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        for (rate, first_size, second_size) in [
            (44_100, FftSize::S512, FftSize::S1024),
            (48_000, FftSize::S2048, FftSize::S512),
            (96_000, FftSize::S4096, FftSize::S2048),
        ] {
            let mut graph = PatchGraph::default();
            graph.node_count = 2;
            graph.nodes[0].id = 1;
            graph.nodes[0].module = PatchModule::Seance {
                size: first_size, seed: 17, mix: 1.0,
                release_ms: leviathan_dsp::patchbay::SEANCE_RELEASE_MS,
                slots: [
                    SeanceSlotConfig::Freeze { active: true, drift: 0.02 },
                    SeanceSlotConfig::Scramble {
                        range_semitones: 7.0, hold_frames: 2, phase_diffuse: 0.2,
                    },
                    SeanceSlotConfig::Wipe { wipe: -0.35, soft: 0.2 },
                    SeanceSlotConfig::Bridge { thresh_dbfs: -72.0, hyst_db: 3.0, slew_ms: 2.0 },
                ],
            };
            graph.nodes[1].id = 2;
            graph.nodes[1].module = PatchModule::Seance {
                size: second_size, seed: 93, mix: 1.0,
                release_ms: leviathan_dsp::patchbay::SEANCE_RELEASE_MS,
                slots: [
                    SeanceSlotConfig::Cross { mode: CrossMode::Morph, depth: 0.35, smooth: 0.2 },
                    SeanceSlotConfig::Scramble {
                        range_semitones: 3.0, hold_frames: 3, phase_diffuse: 0.1,
                    },
                    SeanceSlotConfig::Wipe { wipe: -0.15, soft: 0.3 },
                    SeanceSlotConfig::Bridge { thresh_dbfs: -72.0, hyst_db: 3.0, slew_ms: 2.0 },
                ],
            };
            let cables = [
                PatchCable { source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 1, port: 0 } },
                PatchCable { source: PatchSource::LaneAudio(3), dest: PatchDest::NodeIn { node_id: 2, port: 0 } },
                PatchCable { source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 2, port: 1 } },
                PatchCable { source: PatchSource::NodeOut { node_id: 1, port: 0 }, dest: PatchDest::LaneAudioReturn(0) },
                PatchCable { source: PatchSource::NodeOut { node_id: 2, port: 0 }, dest: PatchDest::MasterAuxReturn },
                PatchCable { source: PatchSource::NodeOut { node_id: 1, port: 1 }, dest: PatchDest::NodeIn { node_id: 2, port: 3 } },
                PatchCable { source: PatchSource::NodeOut { node_id: 2, port: 1 }, dest: PatchDest::NodeIn { node_id: 1, port: 3 } },
                PatchCable { source: PatchSource::TransportReset, dest: PatchDest::NodeIn { node_id: 1, port: 2 } },
                PatchCable { source: PatchSource::TransportReset, dest: PatchDest::NodeIn { node_id: 2, port: 2 } },
            ];
            graph.cable_count = cables.len() as u8;
            graph.cables[..cables.len()].copy_from_slice(&cables);
            assert!(graph.compile());
            assert!(graph.delayed_cables[5] && graph.delayed_cables[6]);
            let mut dry_stems = Vec::new();
            let mut processed_stems = Vec::new();
            let mut processed_master = Vec::new();
            for (name, enabled, aux_gain) in [
                ("disabled", false, 0.0), ("lane-return", true, 0.0), ("aux-return", true, 0.35),
            ] {
                graph.enabled = enabled;
                graph.aux_gain = aux_gain;
                let mut project = modular_test_project();
                project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
                let saved_graph = project.instruments.patch_studio.clone();
                project = crate::project::decode(&crate::project::encode(project).unwrap()).unwrap();
                assert_eq!(project.instruments.patch_studio, saved_graph);

                let duration = project.patterns[0].duration_beats() * 60.0 / project.bpm;
                let music_frames = (duration * f64::from(rate)).ceil() as usize;
                let tail_seconds = 0.15;
                let frames = music_frames + (tail_seconds * f64::from(rate)).round() as usize;
                let live = render_test_project_live_at(&project, f64::from(rate), music_frames, frames);
                let destination = directory.join(format!("{rate}-{name}"));
                ExportJob::start(project, false, ExportRequest {
                    settings: ExportSettings {
                        sample_rate: rate, tail_seconds, stems: true, encoding: WavEncoding::Float32,
                        ..ExportSettings::default()
                    },
                    destination: destination.clone(),
                }).unwrap().finish().unwrap();

                let master = std::fs::read(destination.join("master.wav")).unwrap();
                let data = master.windows(4).position(|bytes| bytes == b"data").unwrap() + 8;
                assert_eq!(master.len() - data, frames * 8);
                let read = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().unwrap());
                for (n, frame) in master[data..].chunks_exact(8).enumerate() {
                    let actual = (read(&frame[..4]), read(&frame[4..]));
                    assert!(actual.0.is_finite() && actual.1.is_finite());
                    assert_eq!(actual, live[n], "{rate} Hz {name} frame {n}");
                }
                assert!(live.iter().any(|&(l, r)| l.abs() + r.abs() > 0.001));
                let stems: Vec<Vec<u8>> = (0..NUM_LANES).map(|lane| {
                    let stem = std::fs::read_dir(&destination).unwrap().map(|entry| entry.unwrap().path())
                        .find(|path| path.file_name().unwrap().to_string_lossy().starts_with(&format!("{lane}-")))
                        .unwrap();
                    std::fs::read(stem).unwrap()
                }).collect();
                if !enabled {
                    dry_stems = stems;
                } else {
                    // Lane 3 still consumes lane 0's original stream before
                    // the patch replaces lane 0; the processed return is audible.
                    assert_eq!(stems[3], dry_stems[3], "{rate} Hz legacy source tap");
                    assert_ne!(stems[0], dry_stems[0], "{rate} Hz spectral return");
                    assert!(stems[0][data..].chunks_exact(8).any(|f|
                        read(&f[..4]).abs() + read(&f[4..]).abs() > 1e-5));
                    if aux_gain == 0.0 {
                        processed_stems = stems;
                        processed_master = master;
                    } else {
                        // AUX belongs only to the master; every lane stem must
                        // remain sample-identical when its gain changes.
                        assert_eq!(stems, processed_stems, "{rate} Hz AUX leaked into stems");
                        assert_ne!(master, processed_master, "{rate} Hz AUX must be audible");
                    }
                }
            }
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn shader_take_replays_the_clocked_ot2_performance_in_chain_export() {
        use crate::export::{ExportJob, ExportRequest, ExportSettings, ExportSource};
        use crate::project;
        use crate::wav::WavEncoding;
        use leviathan_core::rack_routing::LaneInput;
        use leviathan_dsp::MachineKind;

        let cc = eframe::CreationContext::_new_kittest(eframe::egui::Context::default());
        let app = crate::LeviathanApp::with_audio(&cc, |_, _, _, _, _| Err("Offline".into()));
        let directory =
            std::env::temp_dir().join(format!("leviathan-shader-take-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let song_path = directory.join("return.leviathan.json");

        for from_capture in [false, true] {
            let mut song = app.project_snapshot();
            song.bpm = 120.0;
            let mut phrase = Pattern {
                length: 4,
                ..Pattern::default()
            };
            phrase.lanes[0][..4].fill(NoteCell {
                active: true,
                midi: 51,
                velocity: 120,
                gate_fraction: 1.0,
                lock: SoundLock {
                    machine: MachineKind::OtisTwin as i16,
                    ..Default::default()
                },
                ..Default::default()
            });
            song.patterns = vec![phrase.clone(), phrase];
            assert!(song.chain.push(0));
            assert!(song.chain.push(1));
            if from_capture {
                let pcm = (0..512)
                    .map(|i| {
                        let sign = if i < 256 { 1 } else { -1 };
                        let value = sign * if i % 256 < 128 { 8000 } else { -8000 };
                        [value; 2]
                    })
                    .collect();
                song.instruments.take = Take::new(48_000, pcm);
                song.instruments.routing.inputs[0] = LaneInput::Capture;
            }

            let frames = 48_000;
            let dry = render_test_project_live(&song, 24_000, 24_000);
            song.instruments.shader_bus.route.lane = Some(0);
            let (tx, rx) = rtrb::RingBuffer::new(16);
            let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(32);
            let mut audio = AudioControl::new(tx);
            let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
            let recording = Arc::new(shader_bus::Recorder::new(LaunchTarget::Chain, 0));
            audio.send(AudioCommand::ReplaceProject(Arc::new(
                AudioProject::prepare(&song, 1),
            )));
            audio.send(AudioCommand::Launch(LaunchTarget::Chain));
            audio.send(AudioCommand::Reset);
            audio.send(AudioCommand::RecordShaderTake(recording.clone()));
            audio.send(AudioCommand::SetPlaying {
                playing: true,
                request: 1,
            });
            let mut responded = None;
            const DEVICE_CHANNELS: usize = 16;
            let mut live = vec![[f32::NAN; DEVICE_CHANNELS]; frames];
            for block in live.chunks_mut(113) {
                worker.render_output(block.as_flattened_mut(), DEVICE_CHANNELS, true, |v| v, 0.0);
                if let Some(request) = worker
                    .shader
                    .status()
                    .request
                    .filter(|&r| Some(r) != responded)
                {
                    responded = Some(request);
                    if request.pulse == 3 {
                        audio.send(AudioCommand::ClearShaderField);
                    } else if request.pulse != 2 {
                        let word = if request.pulse % 2 == 0 { 0 } else { 255 };
                        audio.send(AudioCommand::ShaderReply(shader_bus::LumaReply::for_word(
                            request, word, 0,
                        )));
                    }
                }
            }
            audio.send(AudioCommand::FinishShaderTake);
            worker.drain_commands();
            assert!(recording.is_done());
            let take = recording.snapshot().unwrap();
            assert_eq!(take.words, [256, 0, 255, 255, 256, 0, 255, 0]);
            assert!(live[6000..24_000]
                .iter()
                .zip(&dry[6000..])
                .any(|(a, b)| (a[0] - b.0).abs() > 1e-4));
            song.instruments.shader_bus.take = Some(take.clone());
            project::save(&song_path, song).unwrap();
            let reopened = project::load(&song_path).unwrap();
            assert_eq!(reopened.instruments.shader_bus.take.as_ref(), Some(&take));

            let destination = directory.join(if from_capture { "capture" } else { "rom" });
            ExportJob::start(
                reopened,
                false,
                ExportRequest {
                    settings: ExportSettings {
                        source: ExportSource::Chain,
                        encoding: WavEncoding::Float32,
                        stems: true,
                        shader_cv: true,
                        tail_seconds: 0.0,
                        ..Default::default()
                    },
                    destination: destination.clone(),
                },
            )
            .unwrap()
            .finish()
            .unwrap();
            let master = std::fs::read(destination.join("master.wav")).unwrap();
            let start = master.len() - frames * 8;
            assert_eq!(&master[start - 8..start - 4], b"data");
            for (index, frame) in master[start..].chunks_exact(8).enumerate() {
                let left = f32::from_le_bytes(frame[..4].try_into().unwrap());
                let right = f32::from_le_bytes(frame[4..].try_into().unwrap());
                assert_eq!(
                    [left, right],
                    live[index][..2],
                    "capture {from_capture}, sample {index}"
                );
            }
            let cv = std::fs::read(destination.join("shader-bytebus.wav")).unwrap();
            let cv_frame_bytes = shader_bus::CV_CHANNELS * std::mem::size_of::<f32>();
            let cv_start = cv.len() - frames * cv_frame_bytes;
            assert_eq!(&cv[cv_start - 8..cv_start - 4], b"data");
            for (index, (frame, live)) in cv[cv_start..]
                .chunks_exact(cv_frame_bytes)
                .zip(live)
                .enumerate()
            {
                for (channel, bytes) in frame.chunks_exact(4).enumerate() {
                    let value = f32::from_le_bytes(bytes.try_into().unwrap());
                    assert_eq!(
                        value, live[channel + 2],
                        "capture {from_capture}, CV ch {channel}, sample {index}"
                    );
                }
                assert_eq!(
                    live[SHADER_CV_OUTPUT_CHANNELS..],
                    [0.0; DEVICE_CHANNELS - SHADER_CV_OUTPUT_CHANNELS]
                );
            }

            let mut stereo_only = [[f32::NAN; DEVICE_CHANNELS]; 16];
            worker.render_output(stereo_only.as_flattened_mut(), DEVICE_CHANNELS, false, |v| v, 0.0);
            assert_eq!(worker.shader.frame(), Some((0, 255)));
            for frame in stereo_only {
                assert_eq!(frame[2..], [0.0; DEVICE_CHANNELS - 2]);
            }
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn followed_midi_restart_rejects_shader_results_from_the_previous_run() {
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(8);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
        audio.send(AudioCommand::SetShaderRoute(shader_bus::Route {
            lane: Some(0),
            feedback: false,
        }));
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        worker.drain_commands();
        worker.next_stereo();
        let old = worker.shader.status().request.unwrap();

        worker.handle_midi(MidiEvent::Clock);
        worker.handle_midi(MidiEvent::Start);
        assert!(!worker.player.evaluator.playing);
        worker.handle_midi(MidiEvent::Clock);
        worker.next_stereo();
        let fresh = worker.shader.status().request.unwrap();
        assert_eq!(fresh.pulse, 0);
        assert_ne!(fresh.epoch, old.epoch);
        for (request, word) in [(old, 255), (fresh, 0)] {
            audio.send(AudioCommand::ShaderReply(shader_bus::LumaReply::for_word(request, word, 0)));
        }
        worker.drain_commands();
        for _ in 0..5_999 {
            worker.next_stereo();
        }
        assert_eq!(worker.shader.frame(), Some((0, 0)));
    }

    #[test]
    fn note_gate_settings_survive_reload_and_match_live_and_wav() {
        use crate::project;
        use leviathan_dsp::MachineKind;

        let ctx = eframe::CreationContext::_new_kittest(eframe::egui::Context::default());
        let app = crate::LeviathanApp::with_audio(&ctx, |_, _, _, _, _| Err("Offline".into()));
        let mut source = app.project_snapshot();
        source.bpm = 120.0;
        source.lane_patches[0] = LanePatch::for_machine(MachineKind::SubBass);
        source.patterns[0] = Pattern {
            length: 2,
            ..Pattern::default()
        };
        let note = NoteCell {
            active: true,
            midi: 48,
            velocity: 64,
            gate_fraction: 1.0,
            ..NoteCell::default()
        };
        source.patterns[0].lanes[0][0] = note;
        source.patterns[0].lanes[0][1] = NoteCell { velocity: 115, ..note };

        let dir = std::env::temp_dir().join(format!("leviathan-note-gates-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("song.leviathan.json");
        source.instruments.note_gates = NoteGateSettings::default();
        project::save(&path, source).unwrap();
        let mut file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let music = 12_000;
        let frames = music + 2_400;
        let mut loaded = project::load(&path).unwrap();
        assert_eq!(loaded.instruments.note_gates, NoteGateSettings::default());
        let legacy = render_test_project_live(&loaded, music, frames);
        file["version"] = 1.into();
        std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
        let old_v1 = project::load(&path).unwrap();
        assert_eq!(old_v1.instruments.note_gates, NoteGateSettings::default());
        assert_eq!(render_test_project_live(&old_v1, music, frames), legacy);

        let mut gates = NoteGateSettings {
            enabled: true,
            ..Default::default()
        };
        gates.one_shot[2] = true;
        loaded.instruments.note_gates = gates;
        project::save(&path, loaded).unwrap();
        let loaded = project::load(&path).unwrap();
        assert_eq!(loaded.instruments.note_gates, gates);
        let live = render_test_project_live(&loaded, music, frames);
        assert_eq!(live[..6_000], legacy[..6_000]);
        assert_ne!(live[6_000], legacy[6_000]);
        let late_energy = |pcm: &[(f32, f32)]| {
            pcm[music + 1_600..]
                .iter()
                .map(|&(left, right)| left * left + right * right)
                .sum::<f32>()
        };
        assert!(late_energy(&live) < late_energy(&legacy) * 0.01);

        let output = dir.join("song.wav");
        ExportJob::start(
            loaded,
            false,
            ExportRequest {
                settings: ExportSettings {
                    tail_seconds: 0.05,
                    encoding: WavEncoding::Float32,
                    ..ExportSettings::default()
                },
                destination: output.clone(),
            },
        )
        .unwrap()
        .finish()
        .unwrap();
        let wav = std::fs::read(output).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        let data = wav.len() - frames * 8;
        assert_eq!(&wav[data - 8..data - 4], b"data");
        let read = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().unwrap());
        for (frame, &expected) in wav[data..].chunks_exact(8).zip(&live) {
            assert_eq!((read(&frame[..4]), read(&frame[4..])), expected);
        }
    }

    #[test]
    fn kit_and_echo_match_live_and_export_after_project_reload() {
        use crate::export::{ExportJob, ExportRequest, ExportSettings};
        use crate::wav::WavEncoding;
        use crate::project;
        use leviathan_dsp::{default_lane_patches, esp, MachineKind};

        let mut pattern = Pattern { length: 8, rate: PlaybackRate::EightX, ..Pattern::default() };
        for row in 0..8 {
            pattern.lanes[0][row] = NoteCell { active: true, midi: 60 + row as u8, velocity: 127, ..NoteCell::default() };
        }
        let mut lane_patches = default_lane_patches();
        lane_patches[0] = LanePatch::for_machine(MachineKind::OtisKit);
        let mut project = Project {
            bpm: 120.0, master_send: 0.0, delay_mode: Default::default(), bender_params: Default::default(),
            lane_mix: LaneMix::default(), lane_patches, patterns: vec![pattern], selected_pattern: 0,
            chain: PatternChain::default(), samples: Default::default(), sample_regions: Default::default(),
            custom_shader: None, voice_calibration: true, instruments: Default::default(),
        };
        project.lane_mix.channels[0].0.fx_send = 0.85;
        project.instruments.kit.load_factory();
        project.instruments.kit.params[1].reverse = true;
        project.instruments.echo = echo::Params {
            echo_mix: 0.75, space_mix: 0.25, time: 0.52, feedback: 0.9, ..echo::Params::default()
        };
        let dir = std::env::temp_dir().join(format!("leviathan-w8-parity-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kit.leviathan.json");
        let mut energies = Vec::new();
        for (index, mode) in esp::Mode::ALL.into_iter().enumerate() {
            project.instruments.echo.esp = mode;
            let live = render_test_project_live(&project, 6000, 15_600);
            project::save(&path, project).unwrap();
            project = project::load(&path).unwrap();
            let source = project::load(&path).unwrap();
            let destination = dir.join(format!("bounce-{index}"));
            ExportJob::start(source, false, ExportRequest {
                settings: ExportSettings { tail_seconds: 0.2, stems: true, encoding: WavEncoding::Float32, ..ExportSettings::default() },
                destination: destination.clone(),
            }).unwrap().finish().unwrap();
            let decode = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().unwrap());
            let master = std::fs::read(destination.join("master.wav")).unwrap();
            let read = |frame: &[u8]| (decode(&frame[..4]), decode(&frame[4..]));
            let start = master.len() - live.len() * 8;
            assert_eq!(&master[start - 8..start - 4], b"data");
            let frames = master[start..].chunks_exact(8);
            assert_eq!(frames.len(), live.len());
            for (frame, expected) in frames.zip(live.iter()) {
                assert_eq!(read(frame), *expected, "{mode:?}");
            }
            let kit = std::fs::read(destination.join("0-okit.wav")).unwrap();
            assert!(kit[start..].chunks_exact(4).any(|frame| decode(frame).abs() > 0.01));
            let wet = std::fs::read(destination.join("bend.wav")).unwrap();
            let energy: f64 = wet[start..].chunks_exact(4).map(|frame| f64::from(decode(frame)).powi(2)).sum();
            assert!(energy > 0.1);
            energies.push(energy);
        }
        assert!(energies[1..].iter().all(|energy| (energy - energies[0]).abs() > 1e-4));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn calibrated_project_defaults_and_locks_match_live_and_wav() {
        use leviathan_dsp::{default_lane_patches, MachineKind};

        let mut pattern = Pattern {
            length: 2,
            rate: PlaybackRate::EightX,
            ..Pattern::default()
        };
        pattern.lanes[0][0] = NoteCell {
            active: true,
            midi: 60,
            velocity: 118,
            ..NoteCell::default()
        };
        pattern.lanes[0][1] = NoteCell {
            lock: SoundLock {
                mask: 1 << 7,
                values: [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.72],
                ..SoundLock::default()
            },
            ..pattern.lanes[0][0]
        };
        let mut lane_patches = default_lane_patches();
        lane_patches[0] = LanePatch::for_machine_with_calibration(MachineKind::FourOpFm);
        let mut project = Project {
            bpm: 120.0,
            master_send: 0.0,
            delay_mode: Default::default(),
            bender_params: Default::default(),
            lane_mix: LaneMix::default(),
            lane_patches,
            patterns: vec![pattern],
            selected_pattern: 0,
            chain: PatternChain::default(),
            samples: Default::default(),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            instruments: Default::default(),
        };
        // The old calibration/lock contract is tested explicitly in legacy mode.
        project.instruments.opm.legacy_lanes = 1;
        let legacy = render_test_project_live(&project, 1_500, 1_980);

        let dir = std::env::temp_dir().join(format!("leviathan-calibration-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.leviathan.json");
        project.voice_calibration = true;
        crate::project::save(&path, project).unwrap();
        let project = crate::project::load(&path).unwrap();
        assert!(project.voice_calibration);
        assert_eq!(project.lane_patches, lane_patches);
        assert_eq!(project.patterns[0].lanes[0][1].lock.values[7], 0.72);
        let live = render_test_project_live(&project, 1_500, 1_980);
        assert_ne!(live, legacy);

        let destination = dir.join("calibrated.wav");
        ExportJob::start(
            project,
            false,
            ExportRequest {
                destination: destination.clone(),
                settings: ExportSettings {
                    encoding: WavEncoding::Float32,
                    tail_seconds: 0.01,
                    ..ExportSettings::default()
                },
            },
        )
        .unwrap()
        .finish()
        .unwrap();
        let master = std::fs::read(destination).unwrap();
        std::fs::remove_dir_all(dir).unwrap();

        let data_start = master.len() - live.len() * 8;
        assert_eq!(&master[data_start - 8..data_start - 4], b"data");
        for (n, frame) in master[data_start..].chunks_exact(8).enumerate() {
            let left = f32::from_le_bytes(frame[..4].try_into().unwrap());
            let right = f32::from_le_bytes(frame[4..].try_into().unwrap());
            assert_eq!(live[n], (left, right), "frame {n}");
        }
    }

    #[test]
    fn wav_master_matches_live_playback_with_bbus_otis_twin_delay_and_bend() {
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(32);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
        let mut pattern = Pattern {
            length: 2,
            rate: PlaybackRate::EightX,
            ..Pattern::default()
        };
        pattern.lanes[4][0] = NoteCell {
            active: true,
            gate_fraction: 0.8,
            retrig: 3,
            lock: SoundLock {
                mask: 1 << 3,
                ..SoundLock::default()
            },
            ..NoteCell::default()
        };
        pattern.lanes[0][0] = NoteCell {
            active: true,
            gate_fraction: 1.0,
            ..NoteCell::default()
        };
        pattern.lanes[0][1] = pattern.lanes[0][0];
        pattern.lanes[1][0] = pattern.lanes[0][0];
        pattern.automation[0].byte_word = 0xa4;
        pattern.automation[1].byte_override = true;
        let mut lane_patches = leviathan_dsp::default_lane_patches();
        lane_patches[0] = LanePatch::for_machine(leviathan_dsp::MachineKind::ByteBusR2r);
        lane_patches[1] = LanePatch::for_machine(leviathan_dsp::MachineKind::OtisTwin);
        let mut lane_mix = crate::lane_mix::LaneMix::default();
        lane_mix.channels[4].0 = LaneChannel {
            level: 1.0,
            pan: -1.0,
            delay_send: 0.75,
            fx_send: 0.8,
        };
        let mut sample_regions = [SampleRegion::default(); leviathan_dsp::sampler::NUM_BANKS];
        sample_regions[0] = SampleRegion {
            trim_start: 0.05,
            trim_end: 0.2,
            loop_enabled: true,
        };
        let bender_params = BenderParams {
            shift_norm: 0.27,
            feedback: 0.62,
            decay: 0.7,
            freeze: false,
        };
        let project = |freeze| Project {
            bpm: 120.0,
            master_send: 0.0,
            delay_mode: Default::default(),
            bender_params: BenderParams {
                freeze,
                ..bender_params
            },
            lane_patches,
            lane_mix: lane_mix.clone(),
            patterns: vec![pattern.clone()],
            selected_pattern: 0,
            chain: PatternChain::default(),
            samples: Default::default(),
            sample_regions,
            custom_shader: None,
            voice_calibration: false,
            instruments: Default::default(),
        };
        let destination =
            std::env::temp_dir().join(format!("leviathan-mixer-parity-{}", std::process::id()));
        let settings = ExportSettings {
            encoding: WavEncoding::Float32,
            stems: true,
            tail_seconds: 0.07,
            ..ExportSettings::default()
        };
        let bounce = |name, stems, freeze| {
            ExportJob::start(
                project(freeze),
                false,
                ExportRequest {
                    settings: ExportSettings { stems, ..settings },
                    destination: destination.join(name),
                },
            )
            .unwrap()
            .finish()
            .unwrap();
        };
        std::fs::create_dir(&destination).unwrap();
        bounce("wet", true, false);
        bounce("wet.wav", false, false);
        bounce("frozen", true, true);

        let master = std::fs::read(destination.join("wet/master.wav")).unwrap();
        assert_eq!(std::fs::read(destination.join("wet.wav")).unwrap(), master);
        let stem = std::fs::read(destination.join("wet/4-smpl.wav")).unwrap();
        let bbus = std::fs::read(destination.join("wet/0-bbus.wav")).unwrap();
        let otis_twin = std::fs::read(destination.join("wet/1-otis2.wav")).unwrap();
        let bend = std::fs::read(destination.join("wet/bend.wav")).unwrap();
        let frozen_master = std::fs::read(destination.join("frozen/master.wav")).unwrap();
        let frozen_bend = std::fs::read(destination.join("frozen/bend.wav")).unwrap();
        assert_ne!(frozen_master, master);
        assert_eq!(
            std::fs::read(destination.join("frozen/4-smpl.wav")).unwrap(),
            stem
        );
        std::fs::remove_dir_all(destination).unwrap();
        let frames = 1500 + 3360;
        let data_offset = master.len() - frames * 8;
        for bytes in [&master, &stem, &bbus, &otis_twin, &bend, &frozen_bend] {
            assert_eq!(bytes.len(), master.len());
            assert_eq!(&bytes[data_offset - 8..data_offset - 4], b"data");
            let data_len = u32::from_le_bytes(bytes[data_offset - 4..data_offset].try_into().unwrap());
            assert_eq!(data_len as usize, frames * 8);
        }
        let read_channel = |bytes: &[u8], frame: usize, channel: usize| {
            let offset = data_offset + 8 * frame + 4 * channel;
            f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
        };
        for (generation, (freeze, expected)) in [(false, &master), (true, &frozen_master)]
            .into_iter()
            .enumerate()
        {
            let generation = generation as u64 + 1;
            audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(
                &project(freeze),
                generation,
            ))));
            audio.send(AudioCommand::SetPlaying {
                playing: true,
                request: generation * 2,
            });
            worker.drain_commands();
            assert_eq!(worker.synth.sample_bank.regions[0], sample_regions[0]);
            for frame in 0..frames {
                if frame == 1500 {
                    audio.send(AudioCommand::SetPlaying {
                        playing: false,
                        request: generation * 2 + 1,
                    });
                    worker.drain_commands();
                }
                let (left, right) = worker.next_stereo();
                assert_eq!(read_channel(expected, frame, 0), left);
                assert_eq!(read_channel(expected, frame, 1), right);
            }
        }

        let frozen_tail_peak = (1500..frames)
            .map(|frame| read_channel(&frozen_bend, frame, 0).abs())
            .fold(0.0_f32, f32::max);
        assert!(frozen_tail_peak > 0.001, "{frozen_tail_peak}");

        let mut energy = [0.0; 5];
        for frame in 0..frames {
            let stem_right = read_channel(&stem, frame, 1);
            if frame < 1008 {
                assert_eq!(stem_right, 0.0);
                energy[0] += read_channel(&stem, frame, 0).abs();
            } else {
                energy[1] += stem_right.abs();
            }
            energy[2] += read_channel(&bend, frame, 0).abs() + read_channel(&bend, frame, 1).abs();
            energy[3] += read_channel(&bbus, frame, 0).abs();
            energy[4] += read_channel(&otis_twin, frame, 0).abs();
        }
        assert!(energy.iter().all(|&sum| sum > 0.1), "{energy:?}");
    }

    #[test]
    fn long_delay_matches_live_playback_and_crosses_in_the_exported_stem() {
        use leviathan_dsp::{default_lane_patches, MachineKind};

        let mut pattern = Pattern { length: 1, ..Pattern::default() };
        pattern.lanes[0][0] = NoteCell {
            active: true,
            midi: 60,
            velocity: 110,
            ..NoteCell::default()
        };
        let mut lane_mix = LaneMix::default();
        lane_mix.channels[0].0.pan = -1.0;
        lane_mix.channels[0].0.delay_send = 1.0;
        let project = Project {
            bpm: 120.0,
            master_send: 0.0,
            delay_mode: DelayMode::LongPingPong,
            bender_params: Default::default(),
            lane_mix,
            lane_patches: default_lane_patches(),
            patterns: vec![pattern.clone()],
            selected_pattern: 0,
            chain: PatternChain::default(),
            samples: Default::default(),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            instruments: Default::default(),
        };
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(32);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&pattern, 48_000.0, rx, tel_tx, None);
        audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&project, 1))));
        audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
        worker.drain_commands();

        let dir = std::env::temp_dir().join(format!("leviathan-long-delay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let destination = dir.join("stems");
        ExportJob::start(
            project,
            false,
            ExportRequest {
                settings: ExportSettings {
                    encoding: WavEncoding::Float32,
                    stems: true,
                    tail_seconds: 0.35,
                    ..ExportSettings::default()
                },
                destination: destination.clone(),
            },
        )
        .unwrap()
        .finish()
        .unwrap();
        let master = std::fs::read(destination.join("master.wav")).unwrap();
        let stem = std::fs::read(destination.join(format!("0-{}.wav", MachineKind::KickDrum.slug())))
            .unwrap();
        std::fs::remove_dir_all(dir).unwrap();

        let music_frames = 6_000;
        let frames = music_frames + 16_800;
        let data_offset = master.len() - frames * 8;
        assert_eq!(master.len(), stem.len());
        let read_channel = |bytes: &[u8], frame: usize, channel: usize| {
            let offset = data_offset + 8 * frame + 4 * channel;
            f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
        };
        let mut right_peak = 0.0_f32;
        for frame in 0..frames {
            if frame == music_frames {
                audio.send(AudioCommand::SetPlaying { playing: false, request: 2 });
                worker.drain_commands();
            }
            let (left, right) = worker.next_stereo();
            assert_eq!(read_channel(&master, frame, 0), left);
            assert_eq!(read_channel(&master, frame, 1), right);
            let stem_right = read_channel(&stem, frame, 1);
            if frame < 8_000 {
                assert_eq!(stem_right, 0.0);
            }
            right_peak = right_peak.max(stem_right.abs());
        }
        assert!(right_peak > 0.01, "{right_peak}");
    }

    #[test]
    fn freeze_command_holds_audition_tail_through_lane_mute_and_releases_it() {
        let (mut midi, receiver) = MidiControls::new();
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 8_000.0, rx, tel_tx, Some(receiver));
        let mut channels = leviathan_dsp::DEFAULT_LANE_CHANNELS;
        channels[1].fx_send = 1.0;
        audio.send(AudioCommand::SetLaneChannels(channels));
        audio.send(AudioCommand::SetMidiTarget(MidiTarget {
            lane: 1,
            ..MidiTarget::default()
        }));
        midi.inject(MidiEvent::NoteOn {
            key: MidiKey {
                channel: 0,
                note: 57,
            },
            velocity: 110,
        });
        worker.drain_commands();
        let energy = |worker: &mut RtAudioWorker, frames| {
            (0..frames)
                .map(|_| {
                    let (l, r) = worker.next_stereo();
                    l * l + r * r
                })
                .sum::<f32>()
        };
        assert!(energy(&mut worker, 1000) > 0.1);
        audio.send(AudioCommand::SetBenderParams(BenderParams {
            freeze: true,
            ..BenderParams::default()
        }));
        audio.send(AudioCommand::SetLaneAudibleMask(0));
        worker.drain_commands();
        energy(&mut worker, 8_000);
        assert!(energy(&mut worker, 4_000) > 1e-4);
        audio.send(AudioCommand::SetBenderParams(BenderParams::default()));
        worker.drain_commands();
        energy(&mut worker, 8_000);
        assert!(energy(&mut worker, 4_000) < 1e-8);
        assert!(worker.midi_preview[1].unwrap().key.is_some());
    }

    #[test]
    fn full_command_ring_preserves_order_and_snapshot_ownership() {
        let (tx, mut rx) = rtrb::RingBuffer::new(1);
        let mut control = AudioControl::new(tx);
        control.send(AudioCommand::SetBpm(137.0));
        let pattern = Arc::new(Pattern::default());
        let weak = Arc::downgrade(&pattern);

        control.send(AudioCommand::SetPattern { index: 1, pattern });
        control.send(AudioCommand::Launch(LaunchTarget::Pattern(1)));
        assert!(control.has_pending());
        assert!(matches!(rx.pop(), Ok(AudioCommand::SetBpm(137.0))));
        control.flush();
        assert!(matches!(
            rx.pop(),
            Ok(AudioCommand::SetPattern { index: 1, .. })
        ));
        assert!(weak.upgrade().is_some());
        control.flush();
        assert!(weak.upgrade().is_none());
        assert!(matches!(
            rx.pop(),
            Ok(AudioCommand::Launch(LaunchTarget::Pattern(1)))
        ));
        assert!(!control.has_pending());
    }

    #[test]
    fn restored_pattern_and_sample_bank_reach_the_audio_callback_together() {
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, mut tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 8_000.0, rx, tel_tx, None);

        let first = Pattern {
            length: 1,
            ..Pattern::default()
        };
        let mut second = Pattern {
            rate: PlaybackRate::Half,
            ..Pattern::default()
        };
        second.lanes[4][0] = NoteCell {
            active: true,
            midi: 72,
            ..NoteCell::default()
        };
        second.automation[0] = AutomationRow {
            z: 0.75,
            ..AutomationRow::default()
        };
        let mut chain = PatternChain::default();
        chain.push(0);
        chain.push(1);
        let pcm = [0, 4096, -4096, 0];
        let mut samples = core::array::from_fn(|_| None);
        samples[0] = Some(DecodedWav {
            name: "embedded.wav".to_string(),
            samples: Arc::from(pcm),
            c4_rate_hz: 8_000.0,
            original_frames: pcm.len(),
            original_sr: 8_000,
            peaks: sample_peaks(&pcm),
        });
        let project = Project {
            bpm: 120.0,
            master_send: 0.4,
            delay_mode: Default::default(),
            bender_params: BenderParams::default(),
            lane_patches: leviathan_dsp::default_lane_patches(),
            lane_mix: Default::default(),
            patterns: vec![first, second],
            selected_pattern: 1,
            chain,
            samples,
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            instruments: Default::default(),
        };
        audio.send(AudioCommand::SetPlaying {
            playing: true,
            request: 0,
        });
        audio.send(AudioCommand::ReplaceProject(Arc::new(
            AudioProject::prepare(&project, 1),
        )));
        worker.drain_commands();
        assert!(!worker.player.evaluator.playing);
        assert_eq!(worker.player.status().pattern, 1);
        assert_eq!(&worker.synth.sample_bank.waves[0][..pcm.len()], &pcm);

        audio.send(AudioCommand::Launch(LaunchTarget::Chain));
        audio.send(AudioCommand::SetPlaying {
            playing: true,
            request: 0,
        });
        worker.drain_commands();
        for _ in 0..=1000 {
            worker.next_stereo();
        }
        let mut latest = AudioTelemetry::default();
        while let Ok(telemetry) = tel_rx.pop() {
            latest = telemetry;
        }
        assert_eq!(latest.generation, 1);
        assert_eq!(latest.song.chain_entry, Some(1));
        assert_eq!(latest.song.pattern, 1);
        assert_eq!(
            (
                latest.cv.beat,
                latest.cv.row,
                latest.cv.gate_v[4],
                latest.cv.z_v
            ),
            (0.25, 0, 10.0, 7.5)
        );
    }

    #[test]
    fn set_pattern_refreshes_active_timing_and_replace_project_clamps_bank_count() {
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 100.0, rx, tel_tx, None);

        let oversized = Project {
            bpm: 120.0,
            master_send: 0.0,
            delay_mode: Default::default(),
            bender_params: BenderParams::default(),
            lane_patches: leviathan_dsp::default_lane_patches(),
            lane_mix: Default::default(),
            patterns: vec![Pattern::default(); PATTERN_BANK_CAPACITY + 4],
            selected_pattern: PATTERN_BANK_CAPACITY + 2,
            chain: PatternChain::default(),
            samples: core::array::from_fn(|_| None),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            instruments: Default::default(),
        };
        audio.send(AudioCommand::ReplaceProject(Arc::new(
            AudioProject::prepare(&oversized, 2),
        )));
        worker.drain_commands();
        assert_eq!(worker.pattern_count, PATTERN_BANK_CAPACITY);
        assert_eq!(worker.player.status().pattern, PATTERN_BANK_CAPACITY - 1);

        audio.send(AudioCommand::Launch(LaunchTarget::Pattern(0)));
        audio.send(AudioCommand::SetPlaying {
            playing: true,
            request: 0,
        });
        worker.drain_commands();
        for _ in 0..50 {
            worker.next_stereo();
        }
        audio.send(AudioCommand::SetPlaying {
            playing: false,
            request: 0,
        });
        audio.send(AudioCommand::SetPattern {
            index: 0,
            pattern: Arc::new(Pattern {
                length: 4,
                rate: PlaybackRate::FourX,
                ..Pattern::default()
            }),
        });
        audio.send(AudioCommand::SetPlaying {
            playing: true,
            request: 0,
        });
        worker.drain_commands();
        worker.next_stereo();
        assert_eq!(worker.player.status().pattern, 0);
    }

    #[test]
    fn master_peaks_survive_a_full_telemetry_ring() {
        let (_tx, rx) = rtrb::RingBuffer::new(1);
        let (tel_tx, mut tel_rx) = rtrb::RingBuffer::new(1);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
        assert!(worker.tel_tx.push(AudioTelemetry::default()).is_ok());

        let lock = leviathan_core::SoundLock {
            machine: leviathan_dsp::MachineKind::AcidLead as i16,
            mask: 0b101,
            values: [0.98, 0.0, 0.88, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        let cv = CvFrame {
            pitch_v: [-12, -8, -5, 0, 4, 7, 12, 16].map(|semitones| semitones as f32 / 12.0),
            gate_v: [10.0; NUM_LANES],
            velocity_v: [10.0; NUM_LANES],
            locks: [lock; NUM_LANES],
            ..CvFrame::default()
        };
        for _ in 0..512 {
            worker.synth.render_stereo(&cv);
        }
        let peaks = worker.synth.master_peaks();
        assert_eq!(peaks.clipped, [true, true]);

        worker.tel_divider = 255;
        worker.next_stereo();
        assert_eq!(worker.telemetry_snapshots, 0, "a full ring must skip snapshot assembly");
        let _ = tel_rx.pop().unwrap();
        worker.tel_divider = 255;
        worker.next_stereo();
        assert_eq!(worker.telemetry_snapshots, 1);
        let reported = tel_rx.pop().unwrap().master;
        assert_eq!(reported.clipped, peaks.clipped);
        assert!(reported.output[0] >= peaks.output[0] && reported.output[1] >= peaks.output[1]);
        assert_eq!(worker.synth.master_peaks(), MasterPeaks::default());
    }

    #[test]
    fn render_health_counts_complete_frames_and_survives_telemetry_backpressure() {
        let (_tx, rx) = rtrb::RingBuffer::new(1);
        let (tel_tx, mut tel_rx) = rtrb::RingBuffer::new(1);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
        assert!(worker.tel_tx.push(AudioTelemetry { generation: 90, ..Default::default() }).is_ok());
        // Three device channels and one incomplete frame distinguish observed
        // audio frames from both the sample count and the requested block size.
        let mut first = [1.0; 257 * 3 + 1];
        worker.render_output(&mut first, 3, false, |sample| sample, -7.0);
        let completed = worker.render_health;
        assert_eq!(completed.sample_rate_hz, 48_000);
        assert_eq!(completed.frames, 257);
        assert_eq!(completed.frame_budget_ns, 5_354_166);
        assert_eq!(completed.completed_callbacks, 1);
        assert_eq!(worker.telemetry_snapshots, 0);
        assert_eq!(first[first.len() - 1], -7.0);
        assert_eq!(tel_rx.pop().unwrap().generation, 90);

        worker.tel_divider = 255;
        let mut second = [0.0; 32 * 2];
        worker.render_output(&mut second, 2, false, |sample| sample, 0.0);
        // In-render telemetry carries the last completed callback, never a
        // partial duration. The next publication will carry this second block.
        assert_eq!(tel_rx.pop().unwrap().render_health, completed);
        assert_eq!(worker.render_health.frames, 32);
        assert_eq!(worker.render_health.completed_callbacks, 2);
        assert!(worker.render_health.peak_render_ns >= completed.peak_render_ns);
        let before_empty = worker.render_health;
        worker.render_output(&mut [], 2, false, |sample| sample, 0.0);
        assert_eq!(worker.render_health, before_empty);
    }

    #[test]
    fn telemetry_backpressure_preserves_audio_shader_clocks_and_acknowledgements() {
        fn setup(capacity: usize) -> (RtAudioWorker, rtrb::Producer<AudioCommand>, rtrb::Consumer<AudioTelemetry>) {
            let (mut tx, rx) = rtrb::RingBuffer::new(16);
            let (tel_tx, tel_rx) = rtrb::RingBuffer::new(capacity);
            let mut pattern = Pattern { length: 4, ..Pattern::default() };
            pattern.lanes[0][0] = NoteCell { active: true, midi: 48, velocity: 110, ..NoteCell::default() };
            pattern.lanes[1][1] = NoteCell { active: true, midi: 55, velocity: 96, ..NoteCell::default() };
            let worker = RtAudioWorker::new(&pattern, 48_000.0, rx, tel_tx, None);
            assert!(tx.push(AudioCommand::SetBpm(240.0)).is_ok());
            assert!(tx.push(AudioCommand::SetPlaying { playing: true, request: 17 }).is_ok());
            assert!(tx.push(AudioCommand::SetShaderRoute(shader_bus::Route {
                lane: Some(0), ..Default::default()
            })).is_ok());
            (worker, tx, tel_rx)
        }

        let (mut ready, mut ready_tx, mut ready_rx) = setup(256);
        let (mut blocked, mut blocked_tx, mut blocked_rx) = setup(3);
        for generation in [41, 42, 43] {
            assert!(blocked.tel_tx.push(AudioTelemetry { generation, ..Default::default() }).is_ok());
        }
        let mut ready_audio = [0.0_f32; 64 * SHADER_CV_OUTPUT_CHANNELS];
        let mut blocked_audio = ready_audio;
        let mut heard_audio = false;
        let mut saw_bytebus = false;
        for block in 0..128 {
            assert_eq!(ready.shader.status().request, blocked.shader.status().request);
            if let Some(request) = ready.shader.status().request {
                let reply = shader_bus::LumaReply::for_word(request, 0xa5, 0);
                assert!(ready_tx.push(AudioCommand::ShaderReply(reply)).is_ok());
                assert!(blocked_tx.push(AudioCommand::ShaderReply(reply)).is_ok());
            }
            if block == 32 || block == 48 {
                let playing = block == 48;
                let request = block as u64;
                assert!(ready_tx.push(AudioCommand::SetPlaying { playing, request }).is_ok());
                assert!(blocked_tx.push(AudioCommand::SetPlaying { playing, request }).is_ok());
            }
            ready.render_output(&mut ready_audio, SHADER_CV_OUTPUT_CHANNELS, true, |sample| sample, 0.0);
            blocked.render_output(&mut blocked_audio, SHADER_CV_OUTPUT_CHANNELS, true, |sample| sample, 0.0);
            assert_eq!(ready_audio, blocked_audio, "backpressure changed audio or CV in block {block}");
            for frame in ready_audio.chunks_exact(SHADER_CV_OUTPUT_CHANNELS) {
                heard_audio |= frame[..2].iter().any(|sample| sample.abs() > 0.001);
                saw_bytebus |= frame[2..].iter().any(|sample| *sample == 1.0);
            }
            while ready_rx.pop().is_ok() {}
        }
        assert!(heard_audio && saw_bytebus, "exercise audible stereo and returned digital rails");
        assert!(ready.telemetry_snapshots > 0);
        assert_eq!(blocked.telemetry_snapshots, 0);
        assert_eq!(blocked.last_reported_gates, [0.0; NUM_LANES]);
        assert_eq!(blocked.scope_tap.snapshot(), ready.scope_tap.snapshot());
        assert_eq!(blocked.bus_publications, ready.bus_publications);
        assert_eq!(blocked.shader.status().latched, ready.shader.status().latched);
        for generation in [41, 42, 43] {
            assert_eq!(blocked_rx.pop().unwrap().generation, generation, "queued information must stay FIFO");
        }
        assert!(blocked_rx.pop().is_err());

        // Once the UI drains, ordinary event/periodic publication resumes and
        // acknowledges the most recent transport request without replacing FIFO entries.
        let mut recovered = Vec::new();
        for _ in 0..4 {
            blocked.render_output(&mut blocked_audio, SHADER_CV_OUTPUT_CHANNELS, true, |sample| sample, 0.0);
            while let Ok(telemetry) = blocked_rx.pop() { recovered.push(telemetry); }
        }
        assert!(!recovered.is_empty());
        assert!(recovered.iter().all(|telemetry| telemetry.playing && telemetry.play_request == 48));
        assert!(recovered.windows(2).all(|pair| pair[0].cv.beat <= pair[1].cv.beat));
        assert_eq!(blocked.last_reported_gates, recovered.last().unwrap().cv.gate_v);
    }

    #[test]
    fn set_automation_updates_live_cv_and_bytebus_telemetry() {
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, mut tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 100.0, rx, tel_tx, None);

        audio.send(AudioCommand::SetAutomation {
            pattern: 0,
            row: 0,
            automation: AutomationRow {
                z: 0.8,
                roll: -0.5,
                feedback: 0.6,
                byte_word: 0b0000_0101,
                byte_override: false,
            },
        });
        audio.send(AudioCommand::SetPlaying {
            playing: true,
            request: 0,
        });
        worker.drain_commands();
        worker.next_stereo();

        let telemetry = tel_rx.pop().unwrap();
        assert!((telemetry.cv.z_v - 8.0).abs() < 1e-4);
        assert!((telemetry.cv.roll_v - (-2.5)).abs() < 1e-4);
        assert!((telemetry.cv.feedback_v - 6.0).abs() < 1e-4);
        assert!(telemetry.cv.bytebus_v[0] > 5.0);
        assert!(telemetry.cv.bytebus_v[1] < 5.0);
        assert!(telemetry.cv.bytebus_v[2] > 5.0);
    }

    #[test]
    fn note_preview_is_audible_then_sequence_plays_the_edited_note() {
        let (mut tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, mut telemetry) = rtrb::RingBuffer::new(128);
        let lane = 2;
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
        let mut output = [0.0f32; 512];
        worker.render_output(&mut output, 2, false, |v| v, 0.0);
        assert!(output.iter().all(|&v| v == 0.0));
        let cell = NoteCell { active: true, midi: 72, velocity: 110, ..NoteCell::default() };
        assert!(tx.push(AudioCommand::SetCell { pattern: 0, lane, row: 3, cell }).is_ok());
        assert!(tx.push(AudioCommand::PreviewStep { lane, cell }).is_ok());
        worker.render_output(&mut output, 2, false, |v| v, 0.0);
        assert!(output.iter().any(|&v| v.abs() > 1e-4));
        assert_eq!(worker.patterns[0].lanes[lane][3], cell);
        assert_eq!(worker.step_preview.as_ref().unwrap().remaining, 6720 - 256);
        assert!(!worker.player.evaluator.playing);
        // No synthetic gate is published to external sequencer outputs.
        while let Ok(t) = telemetry.pop() {
            assert_eq!(t.cv.gate_v[lane], 0.0);
        }
        for _ in 0..28 {
            worker.render_output(&mut output, 2, false, |v| v, 0.0);
        }
        assert!(worker.step_preview.is_none());
        while telemetry.pop().is_ok() {}
        assert!(tx.push(AudioCommand::PlayFromRow {pattern: 0, row: 3, request: 1}).is_ok());
        assert!(tx.push(AudioCommand::PreviewStep {lane, cell}).is_ok());
        worker.render_output(&mut output, 2, false, |v| v, 0.0);
        assert!(worker.player.evaluator.playing);
        assert!(worker.step_preview.is_none(), "preview must not steal the running lane");
        assert!(std::iter::from_fn(|| telemetry.pop().ok())
            .any(|t| t.cv.gate_v[lane] > 0.0 && t.cv.pitch_v[lane] == 1.0));
        assert!(output.iter().any(|&v| v.abs() > 1e-4));
    }

    #[test]
    fn midi_auditions_when_stopped_and_releases_to_the_running_pattern() {
        let (mut midi, receiver) = MidiControls::new();
        let (mut tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, mut tel_rx) = rtrb::RingBuffer::new(16);
        let mut pattern = Pattern::default();
        pattern.lanes[5][0] = NoteCell {
            active: true,
            midi: 48,
            ..NoteCell::default()
        };
        let mut worker = RtAudioWorker::new(&pattern, 48_000.0, rx, tel_tx, Some(receiver));
        assert!(tx
            .push(AudioCommand::SetMidiTarget(MidiTarget {
                pattern: 0,
                lane: 5,
                row: 0
            }))
            .is_ok());
        let key = MidiKey {
            channel: 2,
            note: 72,
        };
        midi.inject(MidiEvent::NoteOn { key, velocity: 100 });
        worker.drain_commands();
        assert!(!worker.player.evaluator.playing);
        assert_eq!(worker.midi_preview[5].unwrap().pitch, 1.0);
        let energy: f32 = (0..256)
            .map(|_| {
                let (left, right) = worker.next_stereo();
                left.abs() + right.abs()
            })
            .sum();
        assert!(energy > 0.1);
        assert_eq!(tel_rx.pop().unwrap().cv.gate_v, [0.0; NUM_LANES]);

        midi.inject(MidiEvent::Start);
        midi.inject(MidiEvent::NoteOff(MidiKey { channel: 3, ..key }));
        worker.drain_commands();
        worker.next_stereo();
        assert!(worker.player.evaluator.playing);
        assert_eq!(worker.midi_preview[5].unwrap().key, Some(key));
        midi.inject(MidiEvent::NoteOff(key));
        worker.drain_commands();
        worker.next_stereo();
        assert!(worker.midi_preview[5].is_none());
    }

    #[test]
    fn held_midi_preview_follows_lane_mute_and_solo() {
        let (mut midi, receiver) = MidiControls::new();
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 8_000.0, rx, tel_tx, Some(receiver));
        let lane = 5;
        audio.send(AudioCommand::SetLanePatch {
            lane,
            patch: LanePatch::for_machine(leviathan_dsp::MachineKind::ByteBusR2r),
        });
        let key = MidiKey {
            channel: 0,
            note: 72,
        };
        audio.send(AudioCommand::SetMidiTarget(MidiTarget {
            lane,
            ..MidiTarget::default()
        }));
        midi.inject(MidiEvent::NoteOn { key, velocity: 100 });
        worker.drain_commands();

        let peak = |worker: &mut RtAudioWorker, frames| {
            (0..frames)
                .map(|_| {
                    let (left, right) = worker.next_stereo();
                    left.abs().max(right.abs())
                })
                .fold(0.0, f32::max)
        };
        assert!(peak(&mut worker, 64) > 0.01);

        let mut mix = LaneMix {
            solo_mask: 1,
            ..LaneMix::default()
        };
        audio.send(AudioCommand::SetLaneAudibleMask(mix.audible_mask()));
        worker.drain_commands();
        peak(&mut worker, 1024);
        assert!(peak(&mut worker, 64) < 1e-5);

        mix.solo_mask |= 1 << lane;
        mix.mute_mask = 1 << lane;
        audio.send(AudioCommand::SetLaneAudibleMask(mix.audible_mask()));
        worker.drain_commands();
        assert!(peak(&mut worker, 64) < 1e-5);
        assert_eq!(worker.midi_preview[lane].unwrap().key, Some(key));

        mix.mute_mask = 0;
        audio.send(AudioCommand::SetLaneAudibleMask(mix.audible_mask()));
        worker.drain_commands();
        assert!(peak(&mut worker, 128) > 0.01);

        mix.mute_mask = 1 << lane;
        audio.send(AudioCommand::SetLaneAudibleMask(mix.audible_mask()));
        midi.inject(MidiEvent::NoteOff(key));
        worker.drain_commands();
        assert_eq!(worker.midi_preview[lane].unwrap().key, None);
    }

    #[test]
    fn project_replacement_switches_midi_target_and_mix_together() {
        let (mut midi, receiver) = MidiControls::new();
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 8_000.0, rx, tel_tx, Some(receiver));
        let key = MidiKey {
            channel: 0,
            note: 72,
        };
        audio.send(AudioCommand::SetMidiTarget(MidiTarget {
            lane: 5,
            row: 2,
            ..MidiTarget::default()
        }));
        midi.inject(MidiEvent::NoteOn { key, velocity: 100 });
        worker.drain_commands();
        assert_eq!(worker.midi_preview[5].unwrap().key, Some(key));
        worker.next_stereo();

        let mut selected = Pattern::default();
        let lock = SoundLock {
            mask: 1,
            values: [0.7; 8],
            ..SoundLock::default()
        };
        selected.lanes[0][0].lock = lock;
        let project = Project {
            bpm: 120.0,
            master_send: 0.0,
            delay_mode: Default::default(),
            bender_params: BenderParams::default(),
            lane_patches: leviathan_dsp::default_lane_patches(),
            lane_mix: LaneMix {
                mute_mask: 1,
                solo_mask: 0b11, ..LaneMix::default()
            },
            patterns: vec![Pattern::default(), selected],
            selected_pattern: 1,
            chain: PatternChain::default(),
            samples: core::array::from_fn(|
              _| None),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            instruments: Default::default(),
        };
        let snapshot = Arc::new(AudioProject::prepare(&project, 1));
        let retained = Arc::downgrade(&snapshot);
        midi.inject(MidiEvent::Start);
        audio.send(AudioCommand::ReplaceProject(snapshot));
        worker.drain_commands();
        assert!(worker.midi_preview.iter().all(Option::is_none));
        assert!(!worker.player.evaluator.playing);
        assert!(retained.upgrade().is_some());
        audio.flush();
        assert!(retained.upgrade().is_none());

        // A note can arrive before the next UI command reaches the worker.
        midi.inject(MidiEvent::NoteOn { key, velocity: 100 });
        worker.drain_commands();
        let preview = worker.midi_preview[0].expect("preview should use the restored cursor lane");
        assert_eq!(preview.lock, lock);
        for _ in 0..64 {
            assert_eq!(worker.next_stereo(), (0.0, 0.0));
        }
    }

    #[test]
    fn prism_midi_pluck_publishes_string_motion_without_master_analysis() {
        let (mut midi, receiver) = MidiControls::new();
        let (mut tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, mut telemetry) = rtrb::RingBuffer::new(16);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, Some(receiver));
        assert!(tx.push(AudioCommand::SetLanePatch {
            lane: 0, patch: LanePatch::for_machine(leviathan_dsp::MachineKind::PrismHarp),
        }).is_ok());
        let key = MidiKey { channel: 0, note: 50 };
        midi.inject(MidiEvent::NoteOn { key, velocity: 110 });
        midi.inject(MidiEvent::NoteOff(key));
        let mut output = [0.0f32; 1024];
        worker.render_output(&mut output, 2, false, |v| v, 0.0);
        assert!(output.iter().any(|v| v.abs() > 0.001));
        let scope = std::iter::from_fn(|| telemetry.pop().ok()).last().unwrap().scope;
        assert!(scope.prism[0][0] > 0.5);
        assert!(scope.prism[4][0] > 0.001);
    }

    #[test]
    fn midi_note_on_and_off_in_one_batch_still_triggers_audition() {
        let (mut midi, receiver) = MidiControls::new();
        let (_tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut worker =
            RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, Some(receiver));
        let key = MidiKey {
            channel: 0,
            note: 60,
        };
        midi.inject(MidiEvent::NoteOn { key, velocity: 100 });
        midi.inject(MidiEvent::NoteOff(key));
        worker.drain_commands();
        assert!(worker.midi_preview[0].unwrap().key.is_none());
        let energy: f32 = (0..256)
            .map(|_| {
                let (left, right) = worker.next_stereo();
                left.abs() + right.abs()
            })
            .sum();
        assert!(energy > 0.1);
    }

    #[test]
    fn midi_continue_preserves_sample_position_and_start_resets_it() {
        let (mut midi, receiver) = MidiControls::new();
        let (mut tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, mut tel_rx) = rtrb::RingBuffer::new(16);
        let mut worker =
            RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, Some(receiver));
        assert!(tx
            .push(AudioCommand::SetPlaying {
                playing: true,
                request: 7
            })
            .is_ok());
        worker.drain_commands();
        for _ in 0..480 {
            worker.next_stereo();
        }
        while tel_rx.pop().is_ok() {}
        midi.inject(MidiEvent::Stop);
        worker.drain_commands();
        for _ in 0..160 {
            worker.next_stereo();
        }
        let stopped = tel_rx.pop().unwrap();
        assert!(!stopped.playing);
        assert_eq!(stopped.play_request, 7);

        midi.inject(MidiEvent::Continue);
        worker.drain_commands();
        worker.next_stereo();
        let resumed = tel_rx.pop().unwrap();
        assert!(resumed.playing);
        assert_eq!(
            resumed.cv.beat,
            480.0 * EngineConfig::default().bpm / (60.0 * 48_000.0)
        );

        midi.inject(MidiEvent::Start);
        worker.drain_commands();
        worker.next_stereo();
        let started = tel_rx.pop().unwrap();
        assert!(started.playing);
        assert_eq!((started.cv.beat, started.cv.row), (0.0, 0));
    }

    #[test]
    fn play_from_row_reports_the_seek_and_cancels_an_active_capture() {
        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, mut tel_rx) = rtrb::RingBuffer::new(8);
        let (mut port, recorder) = Recorder::channel();
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
        worker.recorder = Some(recorder);
        assert!(port.request(0, leviathan_dsp::CaptureTap::Bend, 4, CaptureTiming::new(48_000, EngineConfig::default().bpm)));
        audio.send(AudioCommand::ArmCapture);
        audio.send(AudioCommand::SetPlaying {
            playing: true,
            request: 1,
        });
        worker.drain_commands();
        worker.next_stereo();
        let capture = tel_rx.pop().unwrap();
        assert_eq!(capture.capture_stage, Stage::Recording);
        assert_eq!(capture.capture_beats_left, Some(4.0));

        audio.send(AudioCommand::PlayFromRow {
            pattern: 0,
            row: 12,
            request: 2,
        });
        worker.drain_commands();
        worker.next_stereo();
        let seek = tel_rx.pop().unwrap();
        assert_eq!(seek.play_request, 2);
        assert!(seek.playing);
        assert_eq!(seek.transport_position, (3.0, 12));
        assert_eq!(seek.capture_stage, Stage::Idle);
        assert!(matches!(
            port.poll().unwrap().outcome,
            crate::capture::Outcome::Cancelled
        ));
    }

    #[test]
    fn percussion_modes_save_reload_and_match_native_wav_at_all_export_rates() {
        use leviathan_dsp::{beater_impulse::BeaterPreset, bessel_membrane::MembranePreset, MachineKind};
        let ctx = eframe::CreationContext::_new_kittest(eframe::egui::Context::default());
        let app = crate::LeviathanApp::with_audio(&ctx, |_, _, _, _, _| Err("Offline".into()));
        let make = || {
            let mut project = app.project_snapshot();
            project.bpm = 240.0;
            project.patterns[0] = Pattern { length: 4, ..Pattern::default() };
            project.master_send = 0.0;
            project.instruments.perc.test_bessel(0, MembranePreset::TightFieldSnare);
            project.instruments.perc.test_beater(1, BeaterPreset::XorGlitchTick);
            project.instruments.perc.lanes[3].engine = crate::perc_ui::Engine::Fof;
            project.instruments.perc.lanes[3].fof_values[2] = 2890.;
            project.instruments.perc.lanes[4].engine = crate::perc_ui::Engine::Scanned;
            project.instruments.perc.lanes[4].scan_values[4] = 0.22;
            project.instruments.perc.lanes[5].engine = crate::perc_ui::Engine::Fpga;
            project.instruments.perc.lanes[5].fpga_sync = 1;
            project.instruments.perc.lanes[5].fpga_rewrite = true;
            project.instruments.perc.lanes[5].fpga_bank = 1;
            project.instruments.perc.lanes[5].fpga_values[0] = 0.34;
            project.instruments.perc.muse.byte_bank = 2;
            project.instruments.perc.muse.lamps[2] = 4;
            project.instruments.perc.muse.lanes[2] = 5;
            project.instruments.perc.muse.depths[2] = 0.55;
            let muse = &mut project.instruments.perc.muse;
            muse.enabled = true;
            muse.lamps[0] = 2;
            muse.lanes[0] = 3;
            muse.knobs[0] = 6;
            muse.depths[0] = 0.45;
            muse.glide_ms[0] = 1200;
            muse.lamps[1] = 9;
            muse.lanes[1] = 4;
            muse.knobs[1] = 5;
            muse.depths[1] = -0.25;
            project.instruments.perc.lanes[3].fof_source = 5;
            project.instruments.perc.lanes[3].fof_blend = 0.8;
            project.instruments.perc.lanes[3].fof_morph = true;
            project.instruments.perc.lanes[3].fof_long = true;
            // A configured backend on another machine must still work on PERC-locked steps.
            project.instruments.perc.test_beater(2, BeaterPreset::SubPunchClick);
            for lane in 0..6 {
                project.lane_patches[lane] = LanePatch::for_machine(
                    if lane == 2 { MachineKind::KickDrum } else { MachineKind::ElectroPerc }
                );
                for row in 0..4 {
                    let mut cell = NoteCell {
                        active: true, midi: 36 + (lane * 9 + row) as u8,
                        velocity: 80 + (row * 9) as u8,
                        gate_fraction: 1.0, retrig: if row == 1 { 3 } else { 1 },
                        ..NoteCell::default()
                    };
                    if lane == 2 && row % 2 == 0 { cell.lock.machine = MachineKind::ElectroPerc as i16; }
                    if row == 2 {
                        cell.lock.mask = (1 << 0) | (1 << 5);
                        cell.lock.values[0] = 0.8;
                        cell.lock.values[5] = 0.2;
                    }
                    project.patterns[0].lanes[lane][row] = cell;
                }
            }
            project
        };
        let dir = std::env::temp_dir().join(format!("leviathan-percussion-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let project_path = dir.join("percussion.leviathan.json");
        crate::project::save(&project_path, make()).unwrap();
        let loaded = crate::project::load(&project_path).unwrap();
        assert_eq!(loaded.instruments.perc, make().instruments.perc);
        for rate in crate::export::SAMPLE_RATES {
            let frames = (loaded.patterns[0].duration_beats() * 60.0 * f64::from(rate) / loaded.bpm).floor() as usize - 1;
            let before = render_test_project_live_at(&make(), f64::from(rate), frames, frames);
            let after = render_test_project_live_at(&loaded, f64::from(rate), frames, frames);
            assert_eq!(before, after, "save/reload at {rate} Hz");
            let destination = dir.join(format!("percussion-{rate}.wav"));
            ExportJob::start(
                crate::project::load(&project_path).unwrap(), false,
                ExportRequest {
                    destination: destination.clone(),
                    settings: ExportSettings {
                        encoding: WavEncoding::Float32, sample_rate: rate,
                        tail_seconds: 0.01, ..ExportSettings::default()
                    },
                },
            ).unwrap().finish().unwrap();
            let wav = std::fs::read(&destination).unwrap();
            let data = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
            assert!(wav.len() >= data + frames * 8);
            let mut energy = 0.0f64;
            for (index, bytes) in wav[data..data + frames * 8].chunks_exact(8).enumerate() {
                let sample = (f32::from_le_bytes(bytes[..4].try_into().unwrap()), f32::from_le_bytes(bytes[4..].try_into().unwrap()));
                assert_eq!(before[index], sample, "native WAV at {rate} Hz frame {index}");
                energy += f64::from(sample.0 * sample.0 + sample.1 * sample.1);
            }
            assert!(energy > 0.1, "PERC render must be audible at {rate} Hz");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn every_voice_option_survives_save_and_reload_sample_for_sample() {
        use crate::project;
        use leviathan_dsp::otis_kit::{FilterTaper, VelocityCurve};
        use leviathan_dsp::MachineKind;

        let ctx = eframe::CreationContext::_new_kittest(eframe::egui::Context::default());
        let app = crate::LeviathanApp::with_audio(&ctx, |_, _, _, _, _| Err("Offline".into()));
        let machines = [
            MachineKind::ByteBusR2r,
            MachineKind::OtisTranswave,
            MachineKind::Fs77FormantFm,
            MachineKind::FourOpFm,
            MachineKind::OtisKit,
            MachineKind::AcidLead,
        ];
        let dir = std::env::temp_dir().join(format!("leviathan-options-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut seed = 0x2545_f491_u32;
        let mut coin = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed & 1 == 1
        };
        for round in 0..6 {
            let mut source = app.project_snapshot();
            source.bpm = 140.0;
            source.voice_calibration = coin();
            source.patterns[0] = Pattern { length: 2, ..Pattern::default() };
            for (lane, machine) in machines.into_iter().enumerate() {
                source.lane_patches[lane] = if source.voice_calibration {
                    LanePatch::for_machine_with_calibration(machine)
                } else {
                    LanePatch::for_machine(machine)
                };
                for row in [0, 3, 6, 9] {
                    source.patterns[0].lanes[lane][row] = NoteCell {
                        active: true,
                        midi: 48 + (row as u8 * 5 + lane as u8 * 3) % 24,
                        velocity: 70 + row as u8 * 5,
                        gate_fraction: if row == 3 { 1.0 } else { 0.5 },
                        ..NoteCell::default()
                    };
                }
            }
            let instruments = &mut source.instruments;
            instruments.kit.load_factory();
            instruments.bbus.cycle_lock = coin();
            instruments.bbus.grit[0] = coin();
            instruments.otis.warm_tables = coin();
            instruments.oversample.enabled = coin();
            instruments.oversample.grit[2] = coin();
            let mut opm = leviathan_dsp::ym2151::OpmChannelPatch::default();
            opm.alg = round as u8 % 8;
            opm.ops[1].tl = 8 + round as u8;
            instruments.opm.patches[3] = Some(opm.into());
            if round % 2 == 1 { instruments.opm.opz_lanes |= 1<<3; }
            instruments.opm.opz_patches[3] = Some(leviathan_dsp::ym2414::Tx81zCleanPreset::from_index(round as usize).patch().into());
            // Exercise persistent Jungle settings, including dormant lane configuration.
            instruments.jungle.test_cyclic(5);
            instruments.splice.test_enabled(2);
            instruments.splice.test_note_tracking(2);
            instruments.perc.test_bessel(0, leviathan_dsp::bessel_membrane::MembranePreset::TightFieldSnare);
            instruments.perc.test_beater(1, leviathan_dsp::beater_impulse::BeaterPreset::XorGlitchTick);
            instruments.note_gates.enabled = coin();
            let kit_lane = &mut instruments.kit.lanes[4];
            kit_lane.raw_output = coin();
            kit_lane.filter_taper = if coin() { FilterTaper::Squared } else { FilterTaper::Linear };
            kit_lane.velocity = if coin() { VelocityCurve::Soft } else { VelocityCurve::Chip };
            kit_lane.clock = round as u8 % 3;

            let (music, frames) = (24_000, 30_000);
            let before = render_test_project_live(&source, music, frames);
            let path = dir.join(format!("round-{round}.leviathan.json"));
            let expected = (
                source.voice_calibration,
                source.instruments.bbus,
                source.instruments.otis,
                source.instruments.oversample,
                source.instruments.note_gates,
                source.instruments.kit.lanes,
            );
            project::save(&path, source).unwrap();
            let loaded = project::load(&path).unwrap();
            assert_eq!(
                (
                    loaded.voice_calibration,
                    loaded.instruments.bbus,
                    loaded.instruments.otis,
                    loaded.instruments.oversample,
                    loaded.instruments.note_gates,
                    loaded.instruments.kit.lanes,
                ),
                expected,
                "round {round}"
            );
            let after = render_test_project_live(&loaded, music, frames);
            assert!(before.iter().any(|&(l, r)| l != 0.0 || r != 0.0), "round {round} is silent");
            assert_eq!(before, after, "round {round}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn midi_worker() -> (RtAudioWorker, MidiControls) {
        let (midi, events) = MidiControls::new();
        let (_tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(4);
        (RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, Some(events)), midi)
    }

    #[test]
    fn stamped_midi_notes_start_on_their_sample_one_block_later() {
        use std::time::Duration;
        let key = MidiKey { channel: 0, note: 48 };
        for (delay_ms, expected) in [(0.0, 0usize), (2.0, 96), (3.5, 168), (5.0, 240)] {
            let (mut worker, mut midi) = midi_worker();
            let t0 = Instant::now();
            worker.begin_block(256, t0);
            for _ in 0..256 {
                worker.next_stereo();
            }
            midi.inject_at(
                MidiEvent::NoteOn { key, velocity: 120 },
                t0 + Duration::from_secs_f64(delay_ms / 1000.0),
            );
            worker.begin_block(256, t0 + Duration::from_secs_f64(256.0 / 48_000.0));
            let first = (0..256).position(|_| worker.next_stereo() != (0.0, 0.0));
            let first = first.expect("the note sounds within the block");
            assert!(
                (expected..=expected + 2).contains(&first),
                "{delay_ms} ms: first sound at frame {first}, expected {expected}"
            );
        }
        // Unstamped events (tests, injected UI events) play at the block start.
        let (mut worker, mut midi) = midi_worker();
        worker.begin_block(256, Instant::now());
        midi.inject(MidiEvent::NoteOn { key, velocity: 120 });
        worker.begin_block(256, Instant::now());
        assert!(worker.next_stereo() != (0.0, 0.0) || worker.next_stereo() != (0.0, 0.0));
    }

    #[test]
    fn midi_clock_sets_tempo_and_holds_phase_from_the_first_tick() {
        use std::time::Duration;
        let (mut worker, mut midi) = midi_worker();
        let block = 256usize;
        let block_seconds = block as f64 / 48_000.0;
        let bpm = 130.0;
        let tick = 60.0 / (bpm * 24.0);
        let t0 = Instant::now();
        let at = |seconds: f64| t0 + Duration::from_secs_f64(seconds);
        // Clock runs for half a second before Start, as gear does when stopped.
        let mut next_tick = 0.0;
        let start_at = 0.5 + 0.3 * tick;
        let mut started = false;
        let mut ticks_after_start = 0u64;
        let mut first_tick_frame = None;
        for k in 0..(12.0 / block_seconds) as usize {
            let now = k as f64 * block_seconds;
            while next_tick < now {
                if !started && next_tick > start_at {
                    midi.inject_at(MidiEvent::Start, at(start_at));
                    started = true;
                }
                midi.inject_at(MidiEvent::Clock, at(next_tick));
                if started {
                    ticks_after_start += 1;
                }
                next_tick += tick;
            }
            worker.begin_block(block, at(now));
            for frame in 0..block {
                let was_playing = worker.player.evaluator.playing;
                worker.next_stereo();
                if !was_playing && worker.player.evaluator.playing && first_tick_frame.is_none() {
                    first_tick_frame = Some(k * block + frame);
                }
            }
            if started && ticks_after_start == 0 {
                assert!(!worker.player.evaluator.playing, "Start waits for the next tick");
            }
        }
        // Start armed until the first tick after it, which plays one block late on its sample.
        let first_tick_time = (start_at / tick).ceil() * tick;
        let expected_frame = ((first_tick_time + block_seconds) * 48_000.0).round() as usize;
        let got = first_tick_frame.expect("transport started");
        assert!(got.abs_diff(expected_frame) <= 2, "started at {got}, expected {expected_frame}");
        let tempo = worker.clock.bpm.expect("tempo estimated");
        assert!((f64::from(tempo) - bpm).abs() < 0.05, "tempo {tempo}");
        // Phase: the transport sits on the tick count, within a 96th of a beat.
        let beat = worker.player.cursor_position(&worker.patterns[..worker.pattern_count]).0;
        let expected = (ticks_after_start - 1) as f64 / 24.0;
        let since_last_tick = (12.0 - (next_tick - tick) - block_seconds).max(0.0) * bpm / 60.0;
        assert!(
            (beat - (expected + since_last_tick)).abs() < 1.0 / 96.0,
            "beat {beat}, ticks say {}",
            expected + since_last_tick
        );
    }

    #[test]
    fn wav_export_matches_live_playback_at_every_sample_rate() {
        use leviathan_dsp::{echo, MachineKind};

        let ctx = eframe::CreationContext::_new_kittest(eframe::egui::Context::default());
        let app = crate::LeviathanApp::with_audio(&ctx, |_, _, _, _, _| Err("Offline".into()));
        let make = || {
        let mut project = app.project_snapshot();
        project.bpm = 128.0;
        let machines = [
            MachineKind::ByteBusR2r,
            MachineKind::OtisTranswave,
            MachineKind::Fs77FormantFm,
            MachineKind::FourOpFm,
            MachineKind::OtisKit,
            MachineKind::AcidLead,
        ];
        project.instruments.jungle.test_cyclic(5);
        // Fixed-ratio and note-tracked inserts, on a synth and the sampler.
        project.instruments.splice.test_enabled(0);
        project.instruments.splice.test_enabled(5);
        project.instruments.splice.test_note_tracking(5);
        project.patterns[0] = Pattern { length: 16, ..Pattern::default() };
        for (lane, machine) in machines.into_iter().enumerate() {
            project.lane_patches[lane] = LanePatch::for_machine_with_calibration(machine);
            project.lane_mix.channels[lane].0.delay_send = 0.3;
            project.lane_mix.channels[lane].0.fx_send = 0.4;
            for row in (lane % 3..16).step_by(3) {
                project.patterns[0].lanes[lane][row] = NoteCell {
                    active: true,
                    midi: 45 + ((row * 7 + lane * 5) % 24) as u8,
                    velocity: 90 + (row as u8 % 4) * 9,
                    gate_fraction: if row % 2 == 0 { 0.5 } else { 1.0 },
                    // Exercise the optional bank source as a machine lock
                    // while retaining the original AcidLead coverage.
                    lock: if lane == 5 && row % 2 == 0 {
                        SoundLock { machine: MachineKind::VarSampler as i16, ..SoundLock::default() }
                    } else { SoundLock::default() },
                    ..NoteCell::default()
                };
            }
        }
        project.instruments.kit.load_factory();
        let mut opm = leviathan_dsp::ym2151::OpmChannelPatch::default();
        opm.alg = 5; opm.fb = 4; opm.ops[1].tl = 15; opm.ops[3].rr = 10;
        project.instruments.opm.patches[3] = Some(opm.into());
        // Explicit OPZ machine override on the FS77 lane; retain the OPM lane.
        project.instruments.opm.opz_lanes = 1<<2;
        project.instruments.opm.opz_patches[2] = Some(leviathan_dsp::ym2414::Tx81zCleanPreset::FixedKnockSub.patch().into());
        project.patterns[0].lanes[2][2].lock.machine = MachineKind::FourOpFm as i16;
        project.instruments.echo = echo::Params { echo_mix: 0.4, feedback: 0.5, ..echo::Params::default() };
        project.bender_params.feedback = 0.4;
        project
        };

        let dir = std::env::temp_dir().join(format!("leviathan-rate-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for rate in crate::export::SAMPLE_RATES {
            let project = make();
            let destination = dir.join(format!("{rate}.wav"));
            ExportJob::start(
                make(),
                false,
                ExportRequest {
                    destination: destination.clone(),
                    settings: ExportSettings {
                        encoding: WavEncoding::Float32,
                        sample_rate: rate,
                        tail_seconds: 0.01,
                        ..ExportSettings::default()
                    },
                },
            )
            .unwrap()
            .finish()
            .unwrap();
            let wav = std::fs::read(&destination).unwrap();
            let data = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
            let frames = (wav.len() - data) / 8;
            // One bar of music, then the tail; compare the music the live
            // transport renders before it is stopped.
            let music = (4.0 * 60.0 * f64::from(rate) / project.bpm).floor() as usize - 1;
            let live = render_test_project_live_at(&project, f64::from(rate), music, music);
            assert!(frames > music, "{rate}: {frames} frames");
            let mut energy = 0.0f64;
            for (n, frame) in wav[data..data + music * 8].chunks_exact(8).enumerate() {
                let left = f32::from_le_bytes(frame[..4].try_into().unwrap());
                let right = f32::from_le_bytes(frame[4..].try_into().unwrap());
                assert_eq!(live[n], (left, right), "{rate} Hz frame {n}");
                energy += f64::from(left * left + right * right);
            }
            assert!(energy > 1.0, "{rate} Hz export is too quiet to compare");
            // LEVIATHAN_KEEP_EXPORTS=<dir> keeps the WAVs for listening or analysis.
            if let Some(keep) = std::env::var_os("LEVIATHAN_KEEP_EXPORTS") {
                let keep = std::path::PathBuf::from(keep);
                std::fs::create_dir_all(&keep).unwrap();
                std::fs::copy(&destination, keep.join(format!("export-{rate}.wav"))).unwrap();
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn optical_master_capture_matches_output_and_excludes_monitor_audition() {
        use leviathan_dsp::CaptureTap;
        use leviathan_dsp::optical_reader::OPTICAL_TABLE_LEN;

        let run = |tap, monitor| {
            let (tx, rx) = rtrb::RingBuffer::new(16);
            let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(8);
            let (mut port, recorder) = Recorder::channel();
            let mut audio = AudioControl::new(tx);
            let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
            worker.recorder = Some(recorder);
            audio.send(AudioCommand::SetBpm(120.0));
            audio.send(AudioCommand::SetOpticalReader(OpticalParams {
                enabled: true, gain: 0.55, scan_hz: 110.0, ..Default::default()
            }));
            let mut frame = OpticalWaveFrame::default();
            for i in 0..OPTICAL_TABLE_LEN {
                let phase = i as f32 / OPTICAL_TABLE_LEN as f32 * core::f32::consts::TAU;
                frame.left[i] = phase.sin();
                frame.right[i] = phase.cos() * 0.6;
            }
            audio.send_optical_frame(frame);
            if monitor {
                let take = Take::new(48_000, vec![[7000, -12000]; 24_001]).unwrap();
                audio.send(AudioCommand::Audition(Arc::new(audition::Request {
                    sample: audition::Sample::Take(take), range: 0..24_001, reverse: false,
                })));
            }
            assert!(port.request(0, tap, 1, CaptureTiming::new(48_000, 120.0)));
            audio.send(AudioCommand::ArmCapture);
            audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
            worker.drain_commands();
            let mut output = Vec::with_capacity(24_000);
            for _ in 0..24_000 {
                let (left, right) = worker.next_stereo();
                output.push([left, right]);
            }
            worker.next_stereo();
            let capture = port.poll().expect("one beat finishes at the worker boundary");
            assert!(matches!(capture.outcome, crate::capture::Outcome::Complete(48_000)));
            assert_eq!(capture.frames.len(), output.len());
            (capture.frames, output)
        };
        let (captured, audible) = run(CaptureTap::Master, false);
        assert!(captured.iter().any(|frame| frame[0].unsigned_abs() > 4000));
        assert!(captured.iter().any(|frame| frame[0] != frame[1]), "stereo is preserved");
        for (actual, expected) in captured.iter().zip(&audible) {
            assert_eq!(*actual, expected.map(|sample| (sample * 32768.0) as i16));
        }
        let (with_monitor, monitored) = run(CaptureTap::Master, true);
        assert_eq!(captured, with_monitor, "monitor audition must not enter the take");
        assert_ne!(audible, monitored, "the monitor really was audible");
        for tap in [CaptureTap::Lane(0), CaptureTap::Bend, CaptureTap::PatchAux] {
            let (other_tap, output) = run(tap, false);
            assert_eq!(audible, output, "capture source must not change playback");
            assert!(other_tap.iter().all(|frame| *frame == [0; 2]));
        }
    }

    #[test]
    fn optical_scanner_telemetry_carries_score_and_morph_values() {
        use leviathan_core::control::{ControlCell, ControlOp, ControlTarget};
        use leviathan_core::morph::MorphEntry;
        use leviathan_dsp::control::{OPTICAL_SLIT_X, OPTICAL_SLIT_SPREAD, OPTICAL_THRESHOLD};

        let (tx, rx) = rtrb::RingBuffer::new(16);
        let (tel_tx, mut tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut pattern = Pattern::default();
        let parameters = [OPTICAL_SLIT_X, OPTICAL_SLIT_SPREAD, OPTICAL_THRESHOLD];
        for (lane, (&parameter, value)) in pattern.controls.lanes.iter_mut()
            .zip(parameters.iter().zip([0.2, 0.12, 0.3]))
        {
            lane.enabled = true;
            lane.target = ControlTarget::Optical { parameter };
            lane.cells[0] = ControlCell { op: ControlOp::Set, value, ..Default::default() };
        }
        let mut worker = RtAudioWorker::new(&pattern, 48_000.0, rx, tel_tx, None);
        let base = OpticalParams { enabled: true, ..Default::default() };
        audio.send(AudioCommand::SetOpticalReader(base));
        audio.send(AudioCommand::PlayFromRow { pattern: 0, row: 0, request: 1 });
        worker.drain_commands();
        for _ in 0..256 { worker.next_stereo(); }
        let mut telemetry = AudioTelemetry::default();
        while let Ok(frame) = tel_rx.pop() { telemetry = frame; }
        assert_eq!((telemetry.optical.slit_x, telemetry.optical.slit_spread, telemetry.optical.threshold),
            (0.2, 0.12, 0.3));

        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        for (entry, (&parameter, value)) in bank.snapshots[0].entries.iter_mut()
            .zip(parameters.iter().zip([0.75, 0.25, 0.85]))
        {
            *entry = MorphEntry { target: ControlTarget::Optical { parameter }, value, depth: 1.0 };
        }
        audio.send(AudioCommand::SetMorphBank(Arc::new(bank)));
        worker.drain_commands();
        for _ in 0..256 { worker.next_stereo(); }
        while let Ok(frame) = tel_rx.pop() { telemetry = frame; }
        for (actual, expected) in [telemetry.optical.slit_x, telemetry.optical.slit_spread, telemetry.optical.threshold]
            .into_iter().zip([0.75, 0.25, 0.85])
        {
            assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
        }
        assert_eq!(worker.optical_base_params, base, "automation must preserve saved settings");
    }

    #[test]
    fn optical_reader_closes_visual_to_audio_loop_into_scope_tap() {
        use leviathan_dsp::optical_reader::{OpticalMode, OpticalParams, OpticalWaveFrame, OPTICAL_TABLE_LEN};

        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(32);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut control = AudioControl::new(cmd_tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, cmd_rx, tel_tx, None);

        control.send(AudioCommand::SetOpticalReader(OpticalParams {
            enabled: true,
            mode: OpticalMode::ContourXY,
            gain: 0.55,
            scan_hz: 110.0,
            tone_hz: 3_000.0,
            ..OpticalParams::default()
        }));
        let mut frame = OpticalWaveFrame::default();
        for i in 0..OPTICAL_TABLE_LEN {
            let phase = (i as f32 / OPTICAL_TABLE_LEN as f32) * core::f32::consts::TAU;
            frame.left[i] = phase.sin();
            frame.right[i] = phase.cos();
        }
        frame.energy = 0.8;
        frame.contour_points = 48;
        control.send_optical_frame(frame);
        worker.drain_commands();

        let mut peak_l = 0.0_f32;
        let mut peak_r = 0.0_f32;
        for _ in 0..2_048 {
            let (l, r) = worker.next_stereo();
            assert!(l.is_finite() && r.is_finite());
            peak_l = peak_l.max(l.abs());
            peak_r = peak_r.max(r.abs());
        }
        assert!(peak_l > 0.15 && peak_r > 0.15, "peak=({peak_l}, {peak_r})");

        // Closed loop verification: optical audio must appear inside audio_tex scope_tap.
        let snap = worker.scope_tap.snapshot();
        let wave_spread = snap
            .wave_l
            .iter()
            .map(|&v| (i16::from(v) - 128).abs())
            .max()
            .unwrap_or(0);
        assert!(wave_spread > 15, "optical signal did not feed audio_tex scope_tap: {wave_spread}");

        control.send(AudioCommand::ClearShaderField);
        worker.drain_commands();
        assert_eq!(worker.next_stereo(), (0.0, 0.0));
    }

    #[test]
    fn performance_morph_bank_slew_midi_cc_and_timeline_control_work_on_rt_worker() {
        use leviathan_core::control::{ControlCell, ControlOp, ControlTarget};
        use leviathan_core::morph::MorphEntry;

        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(32);
        let (tel_tx, mut tel_rx) = rtrb::RingBuffer::new(32);
        let mut control = AudioControl::new(cmd_tx);
        let (mut midi, midi_rx) = MidiControls::new();
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, cmd_rx, tel_tx, Some(midi_rx));
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] = MorphEntry {
            target: ControlTarget::Mixer { lane: 0, parameter: leviathan_dsp::control::MIXER_LEVEL },
            value: 0.0,
            depth: 1.0,
        };
        let shared = Arc::new(bank);
        let weak = Arc::downgrade(&shared);
        control.send(AudioCommand::SetMorphBank(shared));
        control.send(AudioCommand::SetMorphMidiCc(Some(1)));
        worker.drain_commands();
        // Flush drops the retained snapshot once the RT worker has consumed the Arc.
        control.flush();
        assert_eq!(weak.strong_count(), 0);

        // MIDI CC 1 at 127 drives live_morph to 1.0 and slews smooth_morph up.
        midi.inject(MidiEvent::ControlChange {
            channel: 0,
            controller: 1,
            value: 127,
        });
        worker.begin_block(1024, Instant::now());
        for _ in 0..1024 {
            let _ = worker.next_stereo();
        }
        let mut last_tel = None;
        while let Ok(t) = tel_rx.pop() {
            last_tel = Some(t);
        }
        let tel = last_tel.expect("expected telemetry after CC morph");
        assert!(tel.effective_morph > 0.95, "effective_morph={}", tel.effective_morph);

        // A ControlLane targeting Performance::Morph overrides live_morph cleanly.
        let mut pattern = Pattern::default();
        pattern.controls.lanes[0].enabled = true;
        pattern.controls.lanes[0].target = ControlTarget::Performance {
            parameter: leviathan_dsp::control::PERFORMANCE_MORPH,
        };
        pattern.controls.lanes[0].cells[0] = ControlCell {
            op: ControlOp::Set,
            value: 0.25,
            ..Default::default()
        };
        control.send(AudioCommand::SetPattern { index: 0, pattern: Arc::new(pattern) });
        control.send(AudioCommand::PlayFromRow { pattern: 0, row: 0, request: 1 });
        worker.drain_commands();
        for _ in 0..32 {
            let _ = worker.next_stereo();
        }
        assert!((worker.last_effective_morph - 0.25).abs() < 1e-4);
    }

    #[test]
    fn patch_morph_reaches_the_native_host_and_compiled_plan_tracks_pair_changes() {
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use leviathan_core::control::{ControlTarget, RunMode};
        use leviathan_core::morph::MorphEntry;
        use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchNodeDef, PatchSource};
        let mut project = modular_test_project();
        project.patterns[0] = Pattern::default();
        let mut graph = PatchGraph::default();
        graph.node_count = 1;
        graph.nodes[0] = PatchNodeDef { id: 1, pos: [0.0; 2], bypassed: false,
            run_mode: RunMode::Free, module: PatchModule::AquiferSwarm { params: Default::default() } };
        graph.cable_count = 1;
        graph.cables[0] = PatchCable { source: PatchSource::NodeOut { node_id: 1, port: 0 },
            dest: PatchDest::MasterAuxReturn };
        project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
        let base = render_test_project_live(&project, 4096, 4096);
        assert!(base.iter().any(|(l, r)| l.abs().max(r.abs()) > 0.01));
        project.instruments.performance_morph.active_a = 0;
        project.instruments.performance_morph.active_b = 1;
        project.instruments.performance_morph.live_morph = 1.0;
        project.instruments.performance_morph.snapshots[1].entries.push(MorphEntry {
            target: ControlTarget::Patch { node: 1, parameter: 0x1FF }, value: 0.0, depth: 1.0,
        });
        assert!(render_test_project_live(&project, 4096, 4096).iter().all(|&pair| pair == (0.0, 0.0)));

        let (tx, rx) = rtrb::RingBuffer::new(8);
        let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(16);
        let mut audio = AudioControl::new(tx);
        let mut worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, rx, tel_tx, None);
        audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&project, 1))));
        worker.drain_commands();
        assert!(worker.compiled_morph.affects(ControlTarget::Patch { node: 1, parameter: 0 }));
        audio.send(AudioCommand::SetMorphPair { a: 0, b: 2 });
        worker.drain_commands();
        assert!(!worker.compiled_morph.has_active_targets());
        audio.send(AudioCommand::SetMorphPair { a: 0, b: 1 });
        worker.drain_commands();
        assert!(worker.compiled_morph.has_active_targets());
        audio.send(AudioCommand::SetMorphBank(Arc::new(MorphBank::default())));
        worker.drain_commands();
        assert!(!worker.compiled_morph.has_active_targets());
    }

    #[test]
    fn native_and_patch_morph_ramps_match_live_and_wav_at_every_rate() {
        use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
        use leviathan_core::control::{ControlCell, ControlOp, ControlTarget, RunMode};
        use leviathan_core::morph::MorphEntry;
        use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchNodeDef, PatchSource};
        let make = || {
            let mut project = modular_test_project();
            project.instruments.routing = Default::default();
            project.lane_patches[0] = LanePatch::for_machine(leviathan_dsp::MachineKind::FourOpFm);
            let mut graph = PatchGraph::default();
            graph.node_count = 1;
            graph.nodes[0] = PatchNodeDef { id: 1, pos: [0.0; 2], bypassed: false,
                run_mode: RunMode::Free, module: PatchModule::AquiferSwarm { params: Default::default() } };
            graph.cable_count = 1;
            graph.cables[0] = PatchCable { source: PatchSource::NodeOut { node_id: 1, port: 0 },
                dest: PatchDest::MasterAuxReturn };
            project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
            project.instruments.performance_morph.active_a = 0;
            project.instruments.performance_morph.active_b = 1;
            for (target, value) in [(ControlTarget::Patch { node: 1, parameter: 0x1FF }, 0.0),
                (ControlTarget::Voice { lane: 0, parameter: 0x703 }, 100.0)] {
                project.instruments.performance_morph.snapshots[1].entries.push(MorphEntry { target, value, depth: 1.0 });
            }
            let lane = &mut project.patterns[0].controls.lanes[0];
            lane.enabled = true;
            lane.target = ControlTarget::Performance { parameter: leviathan_dsp::control::PERFORMANCE_MORPH };
            lane.cells[0] = ControlCell { op: ControlOp::Set, value: 0.0, ..Default::default() };
            lane.cells[1] = ControlCell { op: ControlOp::Ramp, value: 1.0, beats: 0.0625, ..Default::default() };
            project
        };
        let dir = std::env::temp_dir().join(format!("leviathan-native-morph-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for rate in crate::export::SAMPLE_RATES {
            let destination = dir.join(rate.to_string());
            ExportJob::start(make(), false, ExportRequest { destination: destination.clone(),
                settings: ExportSettings { sample_rate: rate, encoding: WavEncoding::Float32,
                    stems: true, tail_seconds: 0.0, ..Default::default() } }).unwrap().finish().unwrap();
            let bytes = std::fs::read(destination.join("master.wav")).unwrap();
            let start = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
            let frames = rate as usize / 16 - 1;
            let live = render_test_project_live_at(&make(), f64::from(rate), frames, frames);
            assert!(live.iter().any(|(l, r)| l.abs().max(r.abs()) > 0.01));
            for (index, frame) in bytes[start..start + frames * 8].chunks_exact(8).enumerate() {
                let pair = (f32::from_le_bytes(frame[..4].try_into().unwrap()),
                    f32::from_le_bytes(frame[4..].try_into().unwrap()));
                assert_eq!(pair, live[index], "{rate} Hz frame {index}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn audio_reactive_toggle_gates_and_resets_master_analysis_telemetry() {
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(32);
        let (tel_tx, mut tel_rx) = rtrb::RingBuffer::new(32);
        let mut control = AudioControl::new(cmd_tx);
        let mut pat = Pattern::default();
        pat.lanes[0][0] = NoteCell { active: true, midi: 48, velocity: 120, ..Default::default() };
        let mut worker = RtAudioWorker::new(&pat, 48_000.0, cmd_rx, tel_tx, None);

        // Default off: analysis stays zero even when playing audio.
        control.send(AudioCommand::PlayFromRow { pattern: 0, row: 0, request: 1 });
        worker.drain_commands();
        for _ in 0..512 {
            let _ = worker.next_stereo();
        }
        assert_eq!(worker.latest_analysis, AudioAnalysis::default());

        // Turn on: analysis populates non-zero bounded level & bands.
        control.send(AudioCommand::SetAudioReactive(true));
        control.send(AudioCommand::PlayFromRow { pattern: 0, row: 0, request: 2 });
        worker.drain_commands();
        let mut peak_level = 0.0_f32;
        for _ in 0..1024 {
            let _ = worker.next_stereo();
            peak_level = peak_level.max(worker.latest_analysis.level);
        }
        assert!(peak_level > 0.01 && peak_level <= 1.0, "peak_level={peak_level}");
        let mut last_tel = None;
        while let Ok(t) = tel_rx.pop() {
            last_tel = Some(t);
        }
        assert!(last_tel.expect("expected telemetry").analysis.level > 0.0);

        // Turn off: resets cleanly to zero.
        control.send(AudioCommand::SetAudioReactive(false));
        worker.drain_commands();
        assert_eq!(worker.latest_analysis, AudioAnalysis::default());
    }
}

#[cfg(test)]
#[path = "audio_seance_probe.rs"]
mod seance_callback_probe;
