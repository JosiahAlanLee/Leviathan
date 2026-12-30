#[cfg(target_os = "android")]
mod android_files;
#[cfg(target_os = "android")]
mod android_orientation;
mod audio;
#[cfg(target_os="linux")] mod sc_lane;
mod audio_health;
mod audio_widgets;
mod audition;
mod capture;
mod capture_review;
mod clip_lanes;
mod control_ui;
mod phrase_ui;
mod chain_edit;
mod cz_ui;
mod opm_ui;
mod jungle_ui;
mod splice_ui;
mod perc_ui;
mod muse_ui;
#[cfg(target_os="linux")]
mod muse_canvas;
#[cfg(target_os = "linux")]
mod fpga_canvas;
#[cfg(target_os = "linux")]
mod scan_canvas;
mod patch_studio_ui;
mod plugin_ui;
mod sc_snapshot;
mod performance;
mod performance_take;
mod gestures;
mod ans_ui;
mod swarm_ui;
mod patch_host;
mod droid_memory_host;
mod coda_vowel_ui;
mod cartridge_ui;
mod aggregate_ui;
mod transform_ui;
mod disorder_ui;
mod esq1_ui;
mod cz5000_ui;
mod ion_host;
mod ion_panel;
mod ion_patch_ui;
mod ion_ui;
mod dual_av_osc_ui;
mod eq_file;
mod drive_file;
mod drive_ui;
#[cfg(not(target_os = "android"))]
mod album;
#[cfg(not(target_os = "android"))]
mod album_ui;
mod export;
mod export_ui;
mod editing_history;
mod heavy;
mod heavy_ui;
mod gen_ui;
mod gpu_view;
mod spectrum_tap;
mod inspector_ui;
mod instrument_browser;
mod kit;
mod kit_ui;
mod lane_mix;
mod link;
mod bytebus_lan;
mod rack_link;
mod bytebus_studio;
mod locks_ui;
mod master_ui;
mod mastering;
mod midi;
mod midi_output;
mod midi_output_sequence;
mod midi_output_ui;
mod mixer_ui;
mod mix_buses;
mod resonator_ui;
mod convolution;
mod morph_ui;
mod control_lanes_ui;
#[cfg(not(target_os = "android"))]
mod cli_parity;
#[cfg(not(target_os = "android"))]
pub use cli_parity::CliOutcome;
mod param_ui;
mod parametron_ui;
mod shield_ui;
mod provenance;
mod signal_trace;
mod cable_monitor;
mod prism_ui;
mod pcm;
mod project;
mod probes;
mod live_probes;
mod luma_keyer_ui;
mod probe_ui;
#[cfg(all(test, not(target_os = "android")))]
mod probe_tests;
mod rack_ui;
mod rework_ui;
mod sampler_ui;
mod scenes;
mod session_ui;
mod song_patterns;
mod shader_bus;
mod smf;
#[cfg(any(target_os = "android", test))]
mod tablet_ui;
#[cfg(any(target_os = "android", test))]
mod system_bars;
mod tracker_edit;
mod tracker_focus;
mod tracker_grid;
mod tracker_keys;
mod visual_sampler;
mod visual_timeline;
mod wav;
mod workflow_ui;
mod ui_style;

use std::sync::Arc;

use eframe::egui;
use export_ui::ExportUi;
use heavy_ui::HeavyExportUi;
use gen_ui::{GenUi, MidiDestination, MidiFileAction};
use gpu_view::FeedbackViewport;
use lane_mix::LaneMix;
use performance::{Action as PerformanceAction, Source as PerformanceSource};
use leviathan_core::{
    CvFrame, EngineConfig, FillCondition, LaunchTarget, NoteCell, Pattern, PatternChain, SongPlayer, SongStatus,
    SoundLock, NUM_LANES, ROWS_PER_PATTERN,
};
use leviathan_dsp::{default_lane_patches, BenderParams, DelayMode, LanePatch, MachineKind, MasterPeaks};
use link::SoundLinkBridge;
use locks_ui::draw_lane_patch_inspector;
use master_ui::MasterMeters;
use midi::{MidiControls, MidiEvent, MidiReceiver, MidiTarget};
use midi_output_ui::MidiOutputControls;

use audio::{try_start_audio, AudioCommand, AudioControl, AudioProject, AudioTelemetry};
use capture::{CapturePort, Outcome, Recorder, Take};
use sampler_ui::{BankAction, SamplerBankUi};
use session_ui::{ArrangementAction, ProjectAction, ProjectUi};
use tracker_edit::EditHistory;
use tracker_keys::{PatternSync, SubColumn, TrackerCursor};
use workflow_ui::{Deck, TransportShortcut};

const OFFLINE_CLOCK_HZ: f64 = 60.0;

fn starter_pattern_bank() -> Vec<Pattern> {
    let mut patterns = Vec::with_capacity(1);
    project::push_blank_pattern(&mut patterns);
    let pat = &mut patterns[0];
    let bass_notes: [u8; 8] = [42, 42, 45, 42, 49, 47, 45, 43];

    for row in 0..ROWS_PER_PATTERN {
        let step16 = row % 16;
        let bar = row / 16;

        if matches!(step16, 0 | 3 | 6 | 10 | 14) {
            pat.lanes[0][row] = NoteCell {
                active: true,
                midi: 36,
                velocity: if step16 == 0 || step16 == 10 { 124 } else { 104 },
                gate_fraction: 0.45,
                ..NoteCell::default()
            };
        }

        if matches!(step16, 4 | 12) {
            pat.lanes[1][row] = NoteCell {
                active: true,
                midi: 66,
                velocity: 108,
                gate_fraction: 0.35,
                lock: SoundLock {
                    machine: MachineKind::FourOpFm as i16,
                    mask: (1 << 1) | (1 << 3) | (1 << 4) | (1 << 5),
                    values: [0.35, 0.46, 0.65, 0.30, 0.45, 0.22, 0.15, 0.10],
                },
                ..NoteCell::default()
            };
        } else if matches!(step16, 9 | 15) && bar % 2 == 1 {
            pat.lanes[1][row] = NoteCell {
                active: true,
                midi: 73,
                velocity: 96,
                gate_fraction: 0.40,
                lock: SoundLock {
                    machine: MachineKind::FourOpFm as i16,
                    mask: (1 << 1) | (1 << 3) | (1 << 4) | (1 << 6),
                    values: [0.45, 0.82, 0.75, 0.05, 0.55, 0.35, 0.68, 0.20],
                },
                ..NoteCell::default()
            };
        }

        if step16 % 2 == 0 {
            pat.lanes[2][row] = NoteCell {
                active: true,
                midi: bass_notes[step16 / 2],
                velocity: 112,
                gate_fraction: 0.65,
                ..NoteCell::default()
            };
        }

        if step16 % 2 == 1 {
            pat.lanes[3][row] = NoteCell {
                active: true,
                air: true,
                midi: 60,
                velocity: 88,
                gate_fraction: 0.25,
                fill: if step16 >= 13 {
                    FillCondition::WhenFill
                } else {
                    FillCondition::Always
                },
                ..NoteCell::default()
            };
        }

        if step16 == 0 && bar % 2 == 0 {
            pat.lanes[4][row] = NoteCell {
                active: true,
                midi: 54,
                velocity: 108,
                gate_fraction: 0.85,
                lock: SoundLock {
                    machine: MachineKind::VarSampler as i16,
                    mask: (1 << 0) | (1 << 1) | (1 << 3) | (1 << 5) | (1 << 6) | (1 << 7),
                    values: [0.75, 0.62, 0.72, 0.60, 0.05, 0.55, 0.45, 0.85],
                },
                ..NoteCell::default()
            };
        } else if step16 == 8 && bar % 2 == 1 {
            pat.lanes[4][row] = NoteCell {
                active: true,
                midi: 49,
                velocity: 116,
                gate_fraction: 0.50,
                lock: SoundLock {
                    machine: MachineKind::VarSampler as i16,
                    mask: (1 << 0) | (1 << 1) | (1 << 3) | (1 << 7),
                    values: [0.50, 0.12, 0.58, 0.05, 0.0, 0.90, 0.0, 0.15],
                },
                ..NoteCell::default()
            };
        }

        if matches!(step16, 2 | 7 | 11 | 15) {
            pat.lanes[5][row] = NoteCell {
                active: true,
                midi: if step16 == 11 { 69 } else { 57 },
                velocity: 100,
                gate_fraction: 0.40,
                probability: if step16 == 15 { 65 } else { 100 },
                ..NoteCell::default()
            };
        }

        let phase = row as f32 / ROWS_PER_PATTERN as f32;
        pat.automation[row].z = 0.25 + 0.35 * (phase * core::f32::consts::TAU).sin().abs();
        pat.automation[row].roll = 0.30 * (phase * core::f32::consts::TAU).cos();
        pat.automation[row].feedback =
            0.45 + 0.30 * (phase * core::f32::consts::PI * 4.0).sin().abs();
    }
    patterns
}

fn midi_label(midi: u8) -> String {
    const NAMES: [&str; 12] = [
        "C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-",
    ];
    let note = NAMES[(midi % 12) as usize];
    let oct = (midi as i32 / 12) - 1;
    format!("{note}{oct}")
}

struct LeviathanApp {
    #[cfg(target_os = "linux")]
    display_fit: DesktopFit,
    // Stop the callback before dropping the UI's retained command snapshots.
    _audio_stream: Option<audio::AudioStream>,
    patterns: Vec<Pattern>,
    histories: Vec<EditHistory>,
    selected_pattern: usize,
    chain: PatternChain,
    chain_history: editing_history::History<PatternChain>,
    chain_status: String,
    timeline: scenes::timeline::State,
    project_ui: ProjectUi,
    menu_bar_ids: [Option<egui::Id>; 3],
    export_ui: ExportUi,
    heavy_ui: HeavyExportUi,
    #[cfg(not(target_os = "android"))]
    mastering_ui: mastering::MasteringUi,
    #[cfg(not(target_os = "android"))]
    album_ui: album_ui::AlbumUi,
    gen_ui: GenUi,
    #[cfg(target_os="linux")]
    sc_session: Option<u64>,
    project_generation: u64,
    voice_calibration: bool,
    inspector_drag_recorded: bool,
    control_editor: control_ui::ControlEditor,
    deck: Deck,
    edit_lane_patch: bool,
    preview_edits: bool,
    follow_playback: bool,
    followed_row: Option<(usize, usize)>,
    playing: bool,
    fill_active: bool,
    #[cfg(target_os = "android")]
    touch_fill: tablet_ui::TouchFill,
    #[cfg(any(target_os = "android", test))]
    tablet_scrub: tablet_ui::TabletScrub,
    #[cfg(test)]
    exercise_tablet_layout: bool,
    #[cfg(test)]
    simulated_system_bars: Option<system_bars::Edges>,
    #[cfg(target_os = "android")]
    system_bars: Option<system_bars::SystemBars>,
    #[cfg(target_os = "android")]
    android_files: Option<android_files::Files>,
    #[cfg(target_os = "android")]
    android_orientation: Option<android_orientation::Orientation>,
    bpm: f64,
    master_send: f32,
    delay_mode: DelayMode,
    bender_params: BenderParams,
    lane_mix: LaneMix,
    lane_patches: [LanePatch; NUM_LANES],
    master_meters: MasterMeters,
    ir_editor: convolution::Editor,
    bus_meters: [MasterMeters; leviathan_dsp::buses::STRIPS],
    sound_link: SoundLinkBridge,
    rack_link: rack_link::Link,
    bytebus_lan: bytebus_lan::Lan,
    bytebus_studio: bytebus_studio::StudioUi,
    lan_publications: u64,
    lan_last: Option<u8>,
    lan_refreshed: Option<std::time::Instant>,
    midi: MidiControls,
    midi_output: MidiOutputControls,
    midi_output_pending: Option<midi_output::Producer>,
    midi_output_audio_generation: Option<u64>,
    midi_target: MidiTarget,
    play_request: u64,
    applied_play_request: u64,
    cursor: TrackerCursor,
    tracker_focus: tracker_focus::TrackerFocus,
    sampler_ui: SamplerBankUi,
    instruments: Box<project::InstrumentSettings>,
    cz_ui: cz_ui::CzUi,
    opm_ui: opm_ui::OpmUi,
    jungle_ui: jungle_ui::JungleUi,
    splice_ui: splice_ui::SpliceUi,
    #[cfg(target_os = "linux")]
    fpga_canvas: fpga_canvas::Link,
    #[cfg(target_os = "linux")]
    scan_canvas: scan_canvas::Link,
    perc_ui: perc_ui::PercUi,
    patch_studio_ui: Box<patch_studio_ui::PatchStudioUi>,
    droid_memory_ui: droid_memory_host::MemoryUi,
    esq1_ui: esq1_ui::Esq1Ui,
    ion_ui: ion_ui::IonUi,
    droid_memory_seconds: [f32; NUM_LANES],
    morph_ui: morph_ui::MorphUiState,
    control_lanes_ui: control_lanes_ui::ControlLanesUiState,
    effective_morph: f32,
    effective_optical: project::OpticalReaderSettings,
    latest_analysis: leviathan_dsp::AudioAnalysis,
    probe_snapshot: live_probes::Snapshot,
    probe_output: Option<live_probes::SnapshotFile>,
    probe_master_selected: bool,
    latest_patch_tel: leviathan_dsp::patchbay::PatchTelemetry,
    capture_port: CapturePort,
    capture_review: capture_review::CaptureReview,
    rack_panel: rack_ui::RackPanel,
    kit_ui: kit_ui::KitUi,
    rework: rework_ui::ReworkUi,
    echo_timing: leviathan_dsp::echo::Timing,
    show_kit: bool,
    show_waveform: bool,
    visual_sampler: visual_sampler::VisualSampler,
    split_undo: Option<(kit::Kit, kit::Kit)>,
    kit_sounding: [u16; NUM_LANES],
    clips_sounding: clip_lanes::Sounding,
    capture_kit_slot: Option<usize>,
    routed_byte: Option<u8>,
    latest_shader: shader_bus::Status,
    shader_recording: Option<Arc<shader_bus::Recorder>>,
    audio: AudioControl,
    tel_rx: rtrb::Consumer<AudioTelemetry>,
    offline_player: Option<SongPlayer>,
    offline_clock: Option<f64>,
    audio_status: String,
    audio_sample_rate: u32,
    audio_render_health: audio_health::AudioRenderHealth,
    muse_lights:u64,
    #[cfg(target_os="linux")]
    muse_canvas:muse_canvas::Link,
    latest_cv: CvFrame,
    latest_scope: leviathan_gpu::AudioScopeSnapshot,
    take: performance_take::Take,
    offline_pass: performance_take::Pass,
    gesture: Option<gestures::State>,
    latest_song: SongStatus,
    transport_position: (f64, usize),
    viewport: FeedbackViewport,
}

impl LeviathanApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(target_os = "android")]
        let mut app = {
            log::info!("Creating tracker with audio disabled");
            let app = Self::with_audio(cc, |_, _, _, _, _| Err("Audio not started".into()));
            log::info!("Tracker constructed");
            app
        };
        #[cfg(not(target_os = "android"))]
        let mut app = Self::with_audio(cc, try_start_audio);
        if cfg!(target_os = "android") {
            app.deck = Deck::Grid;
        } else {
            app.midi.refresh();
            #[cfg(not(target_os = "android"))]
            if let Ok(path) = std::env::var("LEVIATHAN_OPEN_PROJECT") {
                let path = std::path::PathBuf::from(path);
                if let Ok(proj) = project::load(&path) {
                    app.install_project(proj);
                }
            }
        }
        app
    }

    fn with_audio(
        cc: &eframe::CreationContext<'_>,
        start_audio: impl FnOnce(
            &Pattern,
            rtrb::Consumer<AudioCommand>,
            rtrb::Producer<AudioTelemetry>,
            MidiReceiver,
            Recorder,
        ) -> Result<(audio::AudioStream, String, u32), String>,
    ) -> Self {
        ui_style::configure(&cc.egui_ctx);
        let viewport = FeedbackViewport::new(cc);

        let patterns = starter_pattern_bank();
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::<AudioCommand>::new(256);
        let (tel_tx, tel_rx) = rtrb::RingBuffer::<AudioTelemetry>::new(256);
        let (midi, midi_events) = MidiControls::new();
        let (midi_output, midi_output_producer) = MidiOutputControls::new();
        let (capture_port, recorder) = Recorder::channel();

        let (_audio_stream, offline_player, audio_status, audio_sample_rate) = match start_audio(
            &patterns[0],
            cmd_rx,
            tel_tx,
            midi_events,
            recorder,
        ) {
            Ok((stream, label, rate)) => (Some(stream), None, label, rate),
            Err(label) => (
                None,
                Some(SongPlayer::new(EngineConfig {
                    sample_rate: OFFLINE_CLOCK_HZ,
                    ..EngineConfig::default()
                })),
                label,
                48_000,
            ),
        };

        let mut cursor = TrackerCursor::default();
        cursor.select(4, 0, SubColumn::Note, false);

        let mut app = Self {
            #[cfg(target_os = "linux")]
            display_fit: DesktopFit::default(),
            _audio_stream,
            patterns,
            histories: vec![EditHistory::default()],
            selected_pattern: 0,
            chain: PatternChain::default(),
            chain_history: editing_history::History::default(),
            chain_status: String::new(),
            timeline: Default::default(),
            project_ui: ProjectUi::default(),
            menu_bar_ids: [None; 3],
            export_ui: ExportUi::default(),
            heavy_ui: HeavyExportUi::default(),
            #[cfg(not(target_os = "android"))]
            mastering_ui: mastering::MasteringUi::default(),
            #[cfg(not(target_os = "android"))]
            album_ui: album_ui::AlbumUi::default(),
            gen_ui: GenUi::default(),
            #[cfg(target_os="linux")]
            sc_session: None,
            project_generation: 0,
            // New sessions use calibrated voicing; saved projects keep theirs.
            voice_calibration: true,
            inspector_drag_recorded: false,
            control_editor: Default::default(),
            deck: Deck::default(),
            edit_lane_patch: false,
            preview_edits: true,
            follow_playback: false,
            followed_row: None,
            playing: false,
            fill_active: false,
            #[cfg(target_os = "android")]
            touch_fill: tablet_ui::TouchFill::default(),
            #[cfg(any(target_os = "android", test))]
            tablet_scrub: tablet_ui::TabletScrub::default(),
            #[cfg(test)]
            exercise_tablet_layout: false,
            #[cfg(test)]
            simulated_system_bars: None,
            #[cfg(target_os = "android")]
            system_bars: None,
            #[cfg(target_os = "android")]
            android_files: None,
            #[cfg(target_os = "android")]
            android_orientation: None,
            bpm: 132.0,
            master_send: 0.0,
            delay_mode: DelayMode::default(),
            bender_params: BenderParams::default(),
            lane_mix: LaneMix::default(),
            lane_patches: calibrated_lane_patches(),
            master_meters: MasterMeters::default(),
            ir_editor: Default::default(),
            bus_meters: Default::default(),
            sound_link: SoundLinkBridge::default(),
            rack_link: rack_link::Link::default(),
            bytebus_lan: bytebus_lan::Lan::default(),
            bytebus_studio: bytebus_studio::StudioUi::default(),
            lan_publications: 0,
            lan_last: None,
            lan_refreshed: None,
            midi,
            midi_output,
            midi_output_pending: Some(midi_output_producer),
            midi_output_audio_generation: None,
            midi_target: MidiTarget::default(),
            play_request: 0,
            applied_play_request: 0,
            cursor,
            tracker_focus: tracker_focus::TrackerFocus::default(),
            sampler_ui: SamplerBankUi::default(),
            instruments: Box::new(project::InstrumentSettings {
                note_gates: project::NoteGateSettings {
                    enabled: true,
                    ..Default::default()
                },
                bbus: project::BbusSettings {
                    cycle_lock: true,
                    ..Default::default()
                },
                otis: project::OtisSettings { warm_tables: true },
                oversample: project::OversampleSettings { enabled: true, ..Default::default() },
                ..Default::default()
            }),
            cz_ui: cz_ui::CzUi::default(),
            opm_ui: opm_ui::OpmUi::default(),
            jungle_ui: jungle_ui::JungleUi::default(),
            splice_ui: splice_ui::SpliceUi::default(),
            #[cfg(target_os = "linux")]
            fpga_canvas: Default::default(),
            #[cfg(target_os = "linux")]
            scan_canvas: Default::default(),
            perc_ui: perc_ui::PercUi::default(),
            patch_studio_ui: Box::default(),
            droid_memory_ui: droid_memory_host::MemoryUi::default(),
            esq1_ui: esq1_ui::Esq1Ui::default(),
            ion_ui: ion_ui::IonUi::default(),
            droid_memory_seconds: [0.0; NUM_LANES],
            morph_ui: morph_ui::MorphUiState::default(),
            control_lanes_ui: control_lanes_ui::ControlLanesUiState::default(),
            effective_morph: 0.0,
            effective_optical: Default::default(),
            latest_analysis: leviathan_dsp::AudioAnalysis::default(),
            probe_snapshot: Default::default(),
            probe_output: std::env::var_os("LEVIATHAN_PROBE_OUT")
                .filter(|path| !path.is_empty())
                .map(|path| live_probes::SnapshotFile::new(path.into())),
            probe_master_selected: true,
            latest_patch_tel: Default::default(),
            capture_port,
            capture_review: capture_review::CaptureReview::default(),
            rack_panel: rack_ui::RackPanel::default(),
            kit_ui: kit_ui::KitUi::default(),
            rework: rework_ui::ReworkUi::default(),
            echo_timing: Default::default(),
            show_kit: false,
            show_waveform: true,
            visual_sampler: visual_sampler::VisualSampler::default(),
            split_undo: None,
            kit_sounding: [0; NUM_LANES],
            clips_sounding: Default::default(),
            capture_kit_slot: None,
            routed_byte: None,
            latest_shader: shader_bus::Status::default(),
            shader_recording: None,
            audio: AudioControl::new(cmd_tx),
            tel_rx,
            offline_player,
            offline_clock: None,
            audio_status,
            audio_sample_rate,
            audio_render_health: Default::default(),
            muse_lights:0,
            #[cfg(target_os="linux")]
            muse_canvas:Default::default(),
            latest_cv: CvFrame::default(),
            latest_scope: leviathan_gpu::AudioScopeSnapshot::default(),
            take: Default::default(),
            offline_pass: Default::default(),
            gesture: None,
            latest_song: SongStatus::default(),
            transport_position: (0.0, 0),
            viewport,
        };
        // The audio engine starts from the rack's legacy defaults: give it
        // the session's calibrated voicing and factory patches.
        if app._audio_stream.is_some() {
            app.audio.enable_visual_stream();
            if let Some(producer) = app.midi_output_pending.take() {
                app.send_audio(AudioCommand::InstallMidiOutput(producer));
            }
        }
        app.send_audio(AudioCommand::SetVoiceCalibration(app.voice_calibration));
        for (lane, patch) in app.lane_patches.into_iter().enumerate() {
            app.send_audio(AudioCommand::SetLanePatch { lane, patch });
        }
        app.sync_midi_target();
        app
    }

    #[cfg(target_os = "android")]
    #[inline(never)]
    fn start_diagnostic_audio(&mut self) {
        if self._audio_stream.is_some() { return; }
        self.midi_output.disarm();
        self.midi_output_audio_generation = None;
        log::info!("Starting AAudio on request");
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(256);
        let (tel_tx, tel_rx) = rtrb::RingBuffer::new(256);
        let (capture_port, recorder) = Recorder::channel();
        let (_, midi_events) = MidiControls::new();
        match try_start_audio(&self.patterns[0], cmd_rx, tel_tx, midi_events, recorder) {
            Ok((stream, label, rate)) => {
                self._audio_stream = Some(stream);
                self.audio_sample_rate = rate;
                self.audio = AudioControl::new(cmd_tx);
                self.audio.enable_visual_stream();
                if let Some(producer) = self.midi_output_pending.take() {
                    self.audio.send(AudioCommand::InstallMidiOutput(producer));
                }
                self.tel_rx = tel_rx;
                self.capture_port = capture_port;
                self.rack_panel.timing = None;
                self.offline_player = None;
                self.offline_clock = None;
                self.playing = false;
                self.applied_play_request = self.play_request;
                self.send_audio(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare_at_rate(
                    &self.project_snapshot(),
                    self.project_generation,
                    rate,
                ))));
                self.send_audio(AudioCommand::SetMidiTarget(self.midi_target));
                self.send_audio(AudioCommand::SetFill(self.fill_active));
                log::info!("Started {label}");
                self.audio_status = label;
                self.audio_render_health = Default::default();
            }
            Err(error) => {
                log::error!("AAudio start failed: {error}");
                self.audio_status = error;
            }
        }
    }

    #[cfg(any(target_os = "android", test))]
    fn draw_touch_notes(&mut self, ui: &mut egui::Ui, pattern: usize, portrait: bool) {
        const KEYS: [&str; 12] = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];
        let enabled = self.cursor.row < self.patterns[pattern].length;
        let octave = |app: &mut Self, ui: &mut egui::Ui| {
            if ui.add(egui::Button::new("Oct −").min_size(egui::vec2(46.0, 36.0))).clicked() {
                app.cursor.base_octave = (app.cursor.base_octave - 1).max(1);
            }
            if ui.add(egui::Button::new("Oct +").min_size(egui::vec2(46.0, 36.0))).clicked() {
                app.cursor.base_octave = (app.cursor.base_octave + 1).min(6);
            }
        };
        let key = |app: &mut Self, ui: &mut egui::Ui, semitone: usize, width: f32| {
            if ui.add_enabled(
                enabled,
                egui::Button::new(KEYS[semitone]).min_size(egui::vec2(width, 44.0)),
            ).clicked() {
                let midi = ((app.cursor.base_octave + 1) * 12 + semitone as i32) as u8;
                editing_history::set_scope(ui.ctx(), editing_history::Scope::Pattern);
                app.enter_touch_note(pattern, midi);
            }
        };
        if portrait {
            ui.horizontal(|ui| {
                octave(self, ui);
                ui.label(format!("Octave {}", self.cursor.base_octave));
            });
            let width = ((ui.available_width() - ui.spacing().item_spacing.x * 5.0) / 6.0)
                .max(24.0).floor();
            for offset in [0, 6] {
                ui.horizontal(|ui| {
                    for semitone in offset..offset + 6 {
                        key(self, ui, semitone, width);
                    }
                });
            }
        } else {
            ui.horizontal_wrapped(|ui| {
                octave(self, ui);
                for semitone in 0..KEYS.len() {
                    key(self, ui, semitone, 36.0);
                }
            });
        }
    }

    #[cfg(any(target_os = "android", test))]
    fn draw_landscape_rails(&mut self, ui: &mut egui::Ui, pattern: usize) {
        const KEYS: [&str; 12] = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];
        let button = |label| egui::Button::new(label).min_size(egui::vec2(48.0, 48.0));
        let enabled = self.cursor.row < self.patterns[pattern].length;
        let key = |app: &mut Self, ui: &mut egui::Ui, semitone: usize| {
            if ui.add_enabled(enabled, button(KEYS[semitone])).clicked() {
                let midi = ((app.cursor.base_octave + 1) * 12 + semitone as i32) as u8;
                editing_history::set_scope(ui.ctx(), editing_history::Scope::Pattern);
                app.enter_touch_note(pattern, midi);
            }
        };
        ui.columns(2, |columns| {
            columns[0].horizontal(|ui| {
                if ui.add(button(if self.playing { "Pause" } else { "Play" })).clicked() {
                    self.toggle_playing();
                }
                if ui.add(button("From row")).on_hover_text("Play from edit cursor").clicked() {
                    self.play_from_cursor();
                }
                for semitone in 0..6 {
                    key(self, ui, semitone);
                }
            });
            columns[1].horizontal(|ui| {
                let rail_width = 8.0 * 48.0 + 8.0 * ui.spacing().item_spacing.x;
                ui.add_space((ui.available_width() - rail_width).max(0.0));
                for semitone in 6..12 {
                    key(self, ui, semitone);
                }
                if ui.add(button("Oct −")).clicked() {
                    self.cursor.base_octave = (self.cursor.base_octave - 1).max(1);
                }
                if ui.add(button("Oct +")).clicked() {
                    self.cursor.base_octave = (self.cursor.base_octave + 1).min(6);
                }
            });
        });
    }

    #[cfg(any(target_os = "android", test))]
    fn enter_touch_note(&mut self, pattern: usize, midi: u8) {
        let length = self.patterns[pattern].length.clamp(1, ROWS_PER_PATTERN);
        if self.cursor.row >= length {
            return;
        }
        let update = self.cursor.enter_note(
            &mut self.patterns[pattern],
            &mut self.histories[pattern],
            midi,
            None,
        );
        self.cursor.row = (update.row + self.cursor.edit_step) % length;
        self.send_audio(AudioCommand::SetCell {
            pattern,
            lane: update.lane,
            row: update.row,
            cell: update.cell,
        });
        self.preview_entered_note(update.lane, update.cell);
    }

    #[cfg(any(target_os = "android", test))]
    fn draw_tablet_scrub(&mut self, ui: &mut egui::Ui, pattern: usize) {
        let lane = self.cursor.lane;
        let row = self.cursor.row;
        let cell = self.patterns[pattern].lanes[lane][row];
        let patch = self.lane_patches[lane];
        let enabled = row < self.patterns[pattern].length;
        if let Some((mut drag, up)) =
            self.tablet_scrub.draw(ui, (pattern, lane, row), cell, &patch, enabled)
        {
            self.apply_tablet_scrub(pattern, lane, row, &mut drag, up);
            if drag.recorded_undo {
                editing_history::set_scope(ui.ctx(), editing_history::Scope::Pattern);
                self.tablet_scrub.mark_edit_recorded();
            }
        }
    }

    #[cfg(any(target_os = "android", test))]
    fn apply_tablet_scrub(
        &mut self,
        pattern: usize,
        lane: usize,
        row: usize,
        drag: &mut tablet_ui::ScrubDrag,
        up: f32,
    ) {
        let cell = drag.cell_at(up, &self.lane_patches[lane]);
        if self.patterns[pattern].lanes[lane][row] == cell {
            return;
        }
        if !drag.recorded_undo {
            self.histories[pattern].record_before_edit(&self.patterns[pattern]);
            drag.recorded_undo = true;
        }
        self.patterns[pattern].lanes[lane][row] = cell;
        self.send_audio(AudioCommand::SetCell { pattern, lane, row, cell });
    }

    fn set_fill(&mut self, active: bool) {
        self.perform(PerformanceSource::Manual, PerformanceAction::Fill(active));
    }

    fn midi_output_transport_settled(&self) -> bool {
        self.applied_play_request == self.play_request
            && self.midi_output_audio_generation == Some(self.project_generation)
    }

    fn send_audio(&mut self, command: AudioCommand) {
        if let Some(player) = &mut self.offline_player {
            command.apply_transport(player, &self.patterns);
            self.latest_song = player.status();
            self.transport_position = player.cursor_position(&self.patterns);
            if matches!(
                command,
                AudioCommand::SetPlaying { .. } | AudioCommand::PlayFromRow { .. }
            ) {
                self.offline_clock = None;
                self.applied_play_request = self.play_request;
            }
        } else {
            self.audio.send(command);
        }
    }

    fn toggle_playing(&mut self) {
        self.perform(PerformanceSource::Manual, PerformanceAction::TogglePlay);
    }

    fn set_playing(&mut self, playing: bool) {
        self.perform(PerformanceSource::Manual, PerformanceAction::Play(playing));
    }

    fn play_from_cursor(&mut self) {
        self.perform(PerformanceSource::Manual, PerformanceAction::FromCursor);
    }

    fn advance_offline_transport(&mut self, now: f64) {
        let Some(player) = self.offline_player.as_mut() else {
            return;
        };
        if player.evaluator.playing {
            let clock = self
                .offline_clock
                .get_or_insert(now - 1.0 / OFFLINE_CLOCK_HZ);
            let elapsed = ((now - *clock) * OFFLINE_CLOCK_HZ + 1e-7).floor();
            // Bound work after a suspended window. This fallback only clocks the UI.
            let steps = elapsed.clamp(0.0, 15.0) as usize;
            for _ in 0..steps {
                let (cv, started, tick, motion) = gestures::step(player, &self.patterns, &self.instruments.gestures);
                self.gesture = motion;
                self.latest_cv = cv;
                let m = &self.instruments.performance_morph;
                let state = gestures::State::resolve(motion, m.live_morph, [m.active_a, m.active_b],
                    self.lane_mix.audible_mask(), player.evaluator.fill_active);
                if self.offline_pass.update(player.status(), started, tick, state) {
                    self.take.observe(self.offline_pass, true, &self.chain);
                }
            }
            *clock = if elapsed > 15.0 {
                now
            } else {
                *clock + steps as f64 / OFFLINE_CLOCK_HZ
            };
            if steps > 0 {
                self.transport_position = (self.latest_cv.beat, self.latest_cv.row);
            }
        } else {
            self.take.observe(self.offline_pass, false, &self.chain);
            self.offline_clock = None;
            self.latest_cv = player.step_sample(&self.patterns).0;
            self.transport_position = player.cursor_position(&self.patterns);
        }
        self.latest_song = player.status();
    }

    fn sync_midi_target(&mut self) {
        let target = MidiTarget {
            pattern: self.selected_pattern,
            lane: self.cursor.lane,
            row: self.cursor.row,
        };
        if self.midi_target != target {
            self.midi_target = target;
            self.send_audio(AudioCommand::SetMidiTarget(target));
        }
    }

    fn read_midi(&mut self, ctx: &egui::Context, modal_open: bool) {
        let (_, count) = self.midi.events.begin_batch();
        let record = self.midi.record_armed
            && !modal_open
            && ctx.memory(|memory| memory.top_modal_layer().is_none());
        for _ in 0..count {
            match self.midi.events.pop() {
                Some(MidiEvent::NoteOn { key, velocity }) if record => {
                    editing_history::set_scope(ctx, editing_history::Scope::Pattern);
                    let pattern = self.selected_pattern;
                    let update = self.cursor.enter_note(
                        &mut self.patterns[pattern],
                        &mut self.histories[pattern],
                        key.note,
                        Some(velocity),
                    );
                    self.cursor.last_edit_msg = format!("MIDI {}", midi_label(update.cell.midi));
                    self.send_audio(AudioCommand::SetCell {
                        pattern,
                        lane: update.lane,
                        row: update.row,
                        cell: update.cell,
                    });
                }
                Some(MidiEvent::ControlChange {
                    channel,
                    controller,
                    value,
                }) => {
                    if self.midi.capture_learned_cc(channel, controller) {
                        continue;
                    }
                    let learned = midi::learn::action(
                        &self.instruments.performance_morph.midi_mappings,
                        channel,
                        controller,
                        value,
                    );
                    if let Some(action) = learned {
                        self.perform(PerformanceSource::Controller, action);
                    }
                    if self.instruments.performance_morph.midi_cc == Some(controller) {
                        self.instruments.performance_morph.live_morph =
                            (f32::from(value) / 127.0).clamp(0.0, 1.0);
                    }
                }
                Some(event) => {
                    if let Some(player) = &mut self.offline_player {
                        if event.apply_transport(player, self.patterns.len()) {
                            self.playing = player.evaluator.playing;
                        }
                    }
                }
                None => {}
            }
        }
        let controller_allowed = !modal_open && ctx.memory(|m| m.top_modal_layer().is_none());
        for action in self.midi.performance_batch(ctx, controller_allowed) {
            self.perform(PerformanceSource::Controller, action);
        }
        let allow = controller_allowed && self.playing && self.applied_play_request == self.play_request;
        if let Some(target) = self.midi.observer.poll(
            ctx, allow, self.latest_song, self.patterns.len(), !self.chain.as_slice().is_empty(),
        ) {
            self.perform(PerformanceSource::Observer(self.latest_song), PerformanceAction::Launch(target));
        }
    }

    /// The beat on which the song chain first reaches a pattern, or 0 if it doesn't.
    fn pattern_start_beat(&self, index: usize) -> f64 {
        let chain = self.chain.as_slice();
        let Some(first) = chain.iter().position(|&p| usize::from(p) == index) else { return 0.0 };
        chain[..first].iter().filter_map(|&p| self.patterns.get(usize::from(p))).map(Pattern::duration_beats).sum()
    }

    fn push_full_pattern(&mut self, index: usize) {
        self.send_audio(AudioCommand::SetPattern {
            index,
            pattern: Arc::new(self.patterns[index].clone()),
        });
    }

    fn step_history(&mut self, index: usize, redo: bool) {
        let previous_bpm = self.bpm;
        let history = &mut self.histories[index];
        let pattern = &mut self.patterns[index];
        let changed = if redo {
            history.redo(pattern, &mut self.bpm)
        } else {
            history.undo(pattern, &mut self.bpm)
        };
        if changed {
            self.cursor.last_edit_msg = if redo { "Redo" } else { "Undo" }.to_string();
            if index == self.selected_pattern {
                self.cursor.clamp_to_pattern(self.patterns[index].length);
            }
            self.push_full_pattern(index);
            if self.bpm != previous_bpm {
                self.send_audio(AudioCommand::SetBpm(self.bpm));
            }
        }
    }

    fn import_midi(
        &mut self,
        mut import: smf::Import,
        destination: MidiDestination,
        use_tempo: bool,
    ) -> Result<String, String> {
        let bpm = import.bpm.clamp(40.0, 240.0);
        let tempo_changes = use_tempo && self.bpm != bpm;
        let mut message = match destination {
            MidiDestination::Pattern => {
                let selected = self.selected_pattern;
                let pattern = import.patterns.pop().ok_or("MIDI file has no pattern")?;
                self.histories[selected].record_before_import(
                    &self.patterns[selected],
                    tempo_changes.then_some(self.bpm),
                );
                self.patterns[selected] = pattern;
                self.cursor.anchor = None;
                self.cursor.row = self.cursor.row.min(self.patterns[selected].length - 1);
                self.push_full_pattern(selected);
                format!("Imported pattern {selected:02X}")
            }
            MidiDestination::AppendChain => {
                if !self.chain_editable() {
                    return Err("Pause playback before appending a MIDI chain".into());
                }
                let start = self.patterns.len();
                let count = import.patterns.len();
                let entries = import.chain.as_slice();
                if start + count > project::PATTERN_BANK_CAPACITY {
                    return Err(format!("MIDI chain needs {count} free pattern slots"));
                }
                if self.chain.as_slice().len() + entries.len() > leviathan_core::MAX_CHAIN_ENTRIES {
                    return Err(format!(
                        "MIDI chain needs {} free chain entries",
                        entries.len()
                    ));
                }
                let before_chain = self.chain;
                for pattern in import.patterns {
                    let index = self.patterns.len();
                    self.patterns.push(pattern);
                    self.histories.push(EditHistory::default());
                    self.push_full_pattern(index);
                }
                for &index in entries {
                    self.chain.push((start + usize::from(index)) as u8);
                }
                self.chain_history.observe(&before_chain, &self.chain, "Append MIDI chain".into(), false);
                self.publish_chain_edit();
                format!(
                    "Appended {} chain entries in {count} patterns",
                    entries.len()
                )
            }
            MidiDestination::OpenChain => {
                let count = import.patterns.len();
                let mut project = self.project_snapshot();
                if use_tempo {
                    project.bpm = bpm;
                }
                project.patterns = import.patterns;
                project.selected_pattern = usize::from(import.chain.as_slice()[0]);
                project.chain = import.chain;
                self.install_project(project);
                self.project_ui = ProjectUi::default();
                format!("Opened MIDI project with {count} patterns")
            }
        };
        self.inspector_drag_recorded = false;
        if use_tempo && self.bpm != bpm {
            self.bpm = bpm;
            self.send_audio(AudioCommand::SetBpm(bpm));
        }
        if use_tempo {
            if bpm != import.bpm {
                message.push_str(&format!(" · file tempo limited to {bpm} BPM"));
            }
            if import.tempo_changes {
                message.push_str(" · used the initial tempo");
            }
        }
        if import.dropped_notes > 0 {
            message.push_str(&format!(
                " · {} notes exceeded {NUM_LANES} lanes",
                import.dropped_notes
            ));
        }
        Ok(message)
    }

    fn apply_midi_file(&mut self, action: MidiFileAction) {
        let result = match action {
            MidiFileAction::Import {
                path,
                destination,
                rate,
                use_tempo,
            } => smf::load(&path, rate, destination.scope())
                .and_then(|import| self.import_midi(import, destination, use_tempo)),
            MidiFileAction::Export {
                path,
                scope,
                format,
            } => {
                match scope {
                    smf::Scope::Pattern => smf::save(&path, &[&self.patterns[self.selected_pattern]], self.bpm, format),
                    smf::Scope::Chain => smf::save_chain(&path, &self.patterns, &self.chain, self.fill_active, self.bpm, format),
                }
                    .map(|()| format!("Exported {}", path.display()))
            }
        };
        self.gen_ui.finish(result);
    }

    fn select_pattern(&mut self, index: usize) {
        if self.selected_pattern == index {
            return;
        }
        self.histories[self.selected_pattern].finish_control_edit();
        self.selected_pattern = index;
        self.cursor.anchor = None;
        self.cursor.clamp_to_pattern(self.patterns[index].length);
        self.cursor.moved_this_frame = true;
        self.inspector_drag_recorded = false;
    }

    fn follow_row(&mut self, ctx: &egui::Context, modal_open: bool) -> Option<usize> {
        if !self.follow_playback || !self.playing {
            self.followed_row = None;
            return None;
        }
        if modal_open
            || self.applied_play_request != self.play_request
            || self.cursor.moved_this_frame
        {
            return None;
        }
        if !tracker_focus::owns_keyboard(ctx)
            || ctx.memory(|m| m.any_popup_open())
            || ctx.input(|i| i.pointer.any_down() || i.pointer.any_released())
        {
            return None;
        }
        let (pattern, row) = (self.latest_song.pattern, self.transport_position.1);
        if pattern >= self.patterns.len() || self.followed_row == Some((pattern, row)) {
            return None;
        }
        self.select_pattern(pattern);
        self.cursor.moved_this_frame = false;
        self.followed_row = Some((pattern, row));
        Some(row)
    }

    fn draw_morph_strip(&mut self, ui: &mut egui::Ui, eff_morph: f32) {
        let morph_bar_actions = self.morph_ui.draw_toolbar_strip(
            ui,
            &mut self.instruments.performance_morph,
            eff_morph,
        );
        self.publish_morph(&morph_bar_actions);
    }

    fn draw_performance(&mut self, ui: &mut egui::Ui, eff_morph: f32, preview: Option<egui::TextureId>) {
        self.draw_take(ui);
        self.performance_controls(ui);
        ui.heading("Snapshot morph");
        ui.label("Use Morph to capture two snapshots, then drag between A and B.");
        self.draw_morph_strip(ui, eff_morph);
        ui.label(format!("Effective mix   {:.0}% B", eff_morph * 100.0));
        ui.separator();
        ui.heading("Hardware");
        ui.horizontal_wrapped(|ui| {
            self.bytebus_lan.button(ui);
            self.bytebus_studio.button(ui);
        });
        ui.label("Choose Performance input in MIDI for a dedicated controller.");
        let from = self.latest_song;
        let target = self.midi.observer.rehearsal_target(
            from, self.patterns.len(), !self.chain.as_slice().is_empty(),
        );
        let ready = self.playing && self.play_request == self.applied_play_request;
        let test = ui.add_enabled(ready && target.is_some(), egui::Button::new("Test end of burst"));
        if let Some(target) = target.filter(|_| test.clicked()) {
            self.perform(PerformanceSource::Observer(from), PerformanceAction::Launch(target));
        }
        ui.small(match target {
            _ if !ready => "Start playback to try the Observer cue without hardware.".to_owned(),
            _ if from.queued.is_some() => "A launch is already queued. Wait for the pattern boundary.".to_owned(),
            Some(LaunchTarget::Pattern(i)) => format!("Test queues pattern {i:02X} at the next boundary. Bits mode uses 0."),
            Some(LaunchTarget::Chain) => "Test restarts the song at the next pattern boundary.".to_owned(),
            None => "Add a song entry or choose Next pattern in MIDI → ByteBus Observer.".to_owned(),
        });
        ui.separator();
        ui.heading("Live picture");
        if let Some(id) = preview {
            #[cfg(not(target_os = "android"))]
            ui.toggle_value(&mut self.viewport.projector, "Projector")
                .on_hover_text("Move to a second display and double-click for fullscreen.");
            let width = ui.available_width().min(480.0);
            ui.add(crate::gpu_view::picture(id, egui::vec2(width, width * 9.0 / 16.0)));
        } else {
            ui.label("Projection needs the GPU preview.");
        }
    }

    #[cfg(not(target_os = "android"))]
    fn draw_output(&mut self, ui: &mut egui::Ui) {
        let ready = !self.project_ui.dialog_open() && !self.export_ui.dialog_open()
            && !self.heavy_ui.dialog_open() && !self.mastering_ui.open;
        ui.heading("Mastering");
        ui.label("Set the project master or process a stereo WAV.");
        if ui.add_enabled(ready, egui::Button::new("Mastering…")).clicked() {
            self.mastering_ui.open = true;
        }
        ui.separator();
        ui.heading("Audio and video");
        let entries = self.chain.as_slice().len();
        ui.label(format!("Pattern {:02X}  ·  {entries} song entries", self.selected_pattern));
        if entries == 0 {
            ui.label("Add patterns in Song to export a chain.");
        }
        ui.label("Choose WAV, stems, a movie or a release folder in Export.");
        self.export_ui.toolbar(ui, ready);
        ui.separator();
        ui.heading("Album");
        ui.label("Queue exported WAVs and publish them as an album through Imprint.");
        if ui.add_enabled(ready, egui::Button::new("Album…")).clicked() {
            self.album_ui.open = true;
        }
        ui.separator();
        ui.heading("Game audio");
        ui.label("Create a Heavy score for UZDoom.");
        self.heavy_ui.toolbar(ui, ready);
    }

    fn draw_lane_preview(&mut self, ui: &mut egui::Ui, lane: usize) {
        if ui.add_enabled(!self.playing && self.offline_player.is_none(), egui::Button::new("Hear C-4"))
            .on_hover_text("Pause playback to hear the lane without step locks. Leaves the score unchanged.")
            .on_disabled_hover_text(if self.playing { "Pause playback first." } else { "Audio output is unavailable." })
            .clicked() {
            let cell = NoteCell { active: true, midi: 60, velocity: 100, ..Default::default() };
            self.send_audio(AudioCommand::PreviewStep { lane, cell });
        }
    }

    fn draw_lane_sound(&mut self, ui: &mut egui::Ui, lane: usize) {
        let machine = self.lane_patches[lane].machine;
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(ui_style::lane_color(lane), format!("Lane {}", lane + 1));
            if let Some(choice) = instrument_browser::choose(ui, Some(machine), false) {
                if choice != machine {
                    let patch = locks_ui::defaults(choice, self.voice_calibration);
                    self.lane_patches[lane] = patch;
                    self.send_audio(AudioCommand::SetLanePatch { lane, patch });
                }
            }
            self.draw_lane_preview(ui, lane);
        });
        let patch = self.lane_patches[lane];
        let lock = self.patterns[self.selected_pattern].lanes[lane][self.cursor.row].lock;
        if lock.machine >= 0 {
            ui.colored_label(ui_style::ACCENT_AMBER, format!("Row {:02X} uses a step override · {}",
                self.cursor.row, MachineKind::from_patch_and_lock(&patch, &lock).display_name()));
        }
        if patch.machine == MachineKind::VarSampler {
            if self.instruments.routing.inputs[lane] == leviathan_core::rack_routing::LaneInput::Capture {
                ui.colored_label(ui_style::ACCENT_AMBER, "Capture is the sample source. Select Instrument in Routing to use banks.");
            }
            let bank = self.sampler_ui.lane_bank(&patch);
            let name = self.sampler_ui.bank_label(bank).unwrap_or("Empty");
            if ui.button(format!("Open bank B{bank} · {name}")).clicked() {
                self.sampler_ui.active_bank = bank;
                self.show_waveform = false;
                self.show_kit = false;
                self.deck = Deck::Samples;
            }
        } else if patch.machine == MachineKind::OtisKit && ui.button("Open kit slots").clicked() {
            self.show_waveform = false;
            self.show_kit = true;
            self.deck = Deck::Samples;
        }
        if self.patch_studio_ui.layout == patch_studio_ui::PatchLayoutMode::Off
            && ui.button("Open modular patchbay").clicked() {
            self.patch_studio_ui.layout = patch_studio_ui::PatchLayoutMode::RightSplit;
        }
    }

    fn draw_bank_destination(&mut self, ui: &mut egui::Ui) {
        let lane = self.cursor.lane;
        let patch = &mut self.lane_patches[lane];
        if patch.machine != MachineKind::VarSampler {
            ui.label(format!("Lane {} uses {}. Choose VarSampler in Lane sound to play a bank.",
                lane + 1, patch.machine.display_name()));
            if ui.button("Choose lane instrument").clicked() {
                self.edit_lane_patch = true;
                self.deck = Deck::Voice;
            }
            return;
        }
        if self.instruments.routing.inputs[lane] == leviathan_core::rack_routing::LaneInput::Capture {
            ui.label("This lane plays the captured take. Select Instrument in Routing to use sample banks.");
            if ui.button("Open routing").clicked() { self.deck = Deck::Routing; }
            return;
        }
        let bank = self.sampler_ui.lane_bank(patch);
        let target = self.sampler_ui.active_bank;
        ui.strong(format!("Lane {} bank · B{bank} · {}", lane + 1,
            self.sampler_ui.bank_label(bank).unwrap_or("Empty")));
        if bank != target {
            if let Some(name) = self.sampler_ui.bank_label(target) {
                if ui.button(format!("Use B{target} · {name} on lane {}", lane + 1)).clicked()
                    && self.sampler_ui.assign_bank(patch) {
                    let patch = *patch;
                    self.send_audio(AudioCommand::SetLanePatch { lane, patch });
                }
            } else {
                ui.label(format!("Load a WAV into B{target} before assigning it."));
            }
        }
        let lock = self.patterns[self.selected_pattern].lanes[lane][self.cursor.row].lock;
        if lock.machine >= 0 || lock.has_param(3) {
            ui.colored_label(ui_style::ACCENT_AMBER, "This step has an engine or bank lock. Check Step Lock in Tracker.");
        }
    }

    fn draw_voice_deck(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.edit_lane_patch, false, "Step Lock");
            ui.selectable_value(&mut self.edit_lane_patch, true, "Lane Patch");
        });
        let (lane, row, pattern) = (self.cursor.lane, self.cursor.row, self.selected_pattern);
        self.draw_provenance(ui, lane);
        self.draw_signal_trace(ui, lane);
        if self.edit_lane_patch {
            self.draw_lane_sound(ui, lane);
        }
        let gates = &mut self.instruments.note_gates;
        let before = *gates;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut gates.enabled, "Use note gates")
                .on_hover_text("Release the original voices at gate-off and give each adjacent step its own attack.");
            if gates.enabled {
                ui.checkbox(&mut gates.one_shot[lane], format!("Lane {} one-shot", lane + 1))
                    .on_hover_text("Let the original voices on this lane finish their full decay.");
            }
        });
        let after = *gates;
        if after != before {
            self.send_audio(AudioCommand::SetNoteGates(after));
        }
        self.droid_memory_ui.button(ui, Some(lane));
        let patch = &self.lane_patches[lane];
        let machine = if self.edit_lane_patch {
            patch.machine
        } else {
            let lock = &self.patterns[pattern].lanes[lane][row].lock;
            MachineKind::from_patch_and_lock(patch, lock)
        };
        if machine == MachineKind::PrismHarp { self.prism_strip(ui, lane); }
        if machine == MachineKind::Esq1Hybrid {
            self.esq1_ui.button(ui, &self.instruments.esq1);
        }
        if machine == MachineKind::Ion {
            self.ion_ui.button(ui, lane);
        }
        if machine == MachineKind::FourOpFm {
            self.opm_ui.button(ui,lane,&self.instruments.opm);
            if self.instruments.opm.opz(lane) { ui.small("Native OPZ / TX81Z · the FM4 knobs bend the register patch."); }
            else if !self.instruments.opm.legacy(lane) { ui.small("Native OPM · the FM4 knobs bend the register patch."); }
        }
        if machine == MachineKind::VarSampler {
            self.jungle_ui.button(ui,lane,&self.instruments.jungle);
            if self.instruments.jungle.grain(lane) && self.instruments.routing.inputs[lane] == leviathan_core::rack_routing::LaneInput::Instrument { ui.small("Grain playback · bank/window locks active; legacy timbre macros inactive."); }
        }
        if machine == MachineKind::CzPhaseDist {
            self.cz_ui.button(ui, lane, &self.instruments.cz);
        }
        if machine == MachineKind::ElectroPerc {
            self.perc_ui.button(ui, lane, &self.instruments.perc);
            if self.instruments.perc.muse.panel(ui,self.muse_lights){
                self.send_audio(AudioCommand::SetPerc(self.instruments.perc));
            }
            if let Some(summary) = self.instruments.perc.active_summary(lane) {
                ui.small(summary);
            }
        }
        if machine == MachineKind::ByteBusR2r {
            let bbus = &mut self.instruments.bbus;
            let before = *bbus;
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut bbus.cycle_lock, "BBUS cycle lock · Project")
                    .on_hover_text("Restart the BBUS register every note cycle so it repeats at the note's pitch, like Parallel Sum clocked from an oscillator. Off keeps every lane free-running, as in projects made before this option.");
                if bbus.cycle_lock {
                    ui.checkbox(&mut bbus.grit[lane], format!("BBUS grit · Lane {}", lane + 1))
                        .on_hover_text("Let this lane's BBUS register run free across note cycles: the original, noisier and more digital sound.");
                }
            });
            let after = *bbus;
            if after != before {
                self.send_audio(AudioCommand::SetBbus(after));
            }
        }
        if matches!(
            machine,
            MachineKind::Fs77FormantFm | MachineKind::AcidLead
        ) || (machine == MachineKind::FourOpFm && self.instruments.opm.legacy(lane)) {
            let oversample = &mut self.instruments.oversample;
            let before = *oversample;
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut oversample.enabled, "Oversample FS77, legacy FM4 and Acid · Project")
                    .on_hover_text("Run FS77 and the legacy 4-Op FM operators at four times the output rate and band-limit Acid's saw, so high notes and deep modulation stop folding back as low, inharmonic tones. Off keeps every lane at the original single rate, as in projects made before this option.");
                if oversample.enabled {
                    ui.checkbox(&mut oversample.grit[lane], format!("FM and Acid grit · Lane {}", lane + 1))
                        .on_hover_text("Keep this lane at the original single rate, with its aliasing.");
                }
            });
            let after = *oversample;
            if after != before {
                self.send_audio(AudioCommand::SetOversample(after));
            }
        }
        if machine == MachineKind::OtisTranswave {
            let otis = &mut self.instruments.otis;
            if ui
                .checkbox(&mut otis.warm_tables, "OTIS warm tables · Project")
                .on_hover_text("TableSel alternates bright and warm: the lower half of each quarter plays the original table, the upper half a darker twin. Off keeps the four bright tables only, as in projects made before this option.")
                .changed()
            {
                let otis = *otis;
                self.send_audio(AudioCommand::SetOtis(otis));
            }
        }
        ui.separator();
        if self.edit_lane_patch {
            if ui
                .checkbox(&mut self.voice_calibration, "Voice calibration")
                .on_hover_text("Use calibrated voice levels and tuning. Switching restarts active voices. Reset a lane patch to load its calibrated defaults.")
                .changed()
            {
                self.send_audio(AudioCommand::SetVoiceCalibration(self.voice_calibration));
            }
            if draw_lane_patch_inspector(
                ui,
                lane,
                &mut self.lane_patches[lane],
                self.voice_calibration,
                !self.instruments.opm.legacy(lane),
                self.instruments.jungle.grain(lane) && self.instruments.routing.inputs[lane] == leviathan_core::rack_routing::LaneInput::Instrument,
                self.instruments.perc.lanes[lane],
            ) {
                self.send_audio(AudioCommand::SetLanePatch {
                    lane,
                    patch: self.lane_patches[lane],
                });
            }
        } else if let Some(cell) = inspector_ui::draw_step(
            ui,
            lane,
            row,
            self.patterns[pattern].lanes[lane][row],
            &self.lane_patches[lane],
            self.instruments.kit.lanes[lane].velocity,
            !self.instruments.opm.legacy(lane),
            self.instruments.jungle.grain(lane) && self.instruments.routing.inputs[lane] == leviathan_core::rack_routing::LaneInput::Instrument,
            self.instruments.perc.lanes[lane],
        ) {
            self.record_inspector_undo_once(ui.ctx(), pattern);
            self.patterns[pattern].lanes[lane][row] = cell;
            self.send_audio(AudioCommand::SetCell {
                pattern,
                lane,
                row,
                cell,
            });
        }
    }

    fn poll_probes(&mut self, ctx: &egui::Context) {
        if self.offline_player.is_some() { return; }
        let selected = if self.probe_master_selected { probes::MASTER } else { self.cursor.lane };
        let graph = &self.patch_studio_ui.graph;
        let patch = self.patch_studio_ui.layout != patch_studio_ui::PatchLayoutMode::Off
            && graph.nodes[..usize::from(graph.node_count)].iter()
                .any(|node| matches!(node.module, leviathan_dsp::patchbay::PatchModule::Probe { .. }));
        let selection = live_probes::Selection {
            mixer: self.deck == Deck::Mixer, spectrum: selected, patch, all: self.probe_output.is_some(),
        };
        if let Some(snapshot) = self.audio.update_probes(selection) {
            self.patch_studio_ui.set_probe_readings(&snapshot.nodes);
            self.probe_snapshot = snapshot;
        }
        if selection.is_enabled() {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
        if let Some(output) = &mut self.probe_output {
            if let Err(error) = output.poll(std::time::Instant::now(), &self.probe_snapshot, &self.patch_studio_ui.graph, self.instruments.mixer_eq) {
                eprintln!("Writing live probes to {}: {error}", output.path.display());
            }
        }
    }

    fn draw_mixer_deck(&mut self, ui: &mut egui::Ui) {
        let lane_meters = std::array::from_fn(|lane| self.probe_snapshot.mix[lane]);
        let drive_before = self.instruments.mixer_drive;
        let before = self.instruments.impulse.as_ref().map(|v| v.generation());
        self.lane_mix.mix_buses.draw(ui, &self.bus_meters, self.audio_sample_rate, &mut self.ir_editor, &mut self.instruments.impulse);
        if before != self.instruments.impulse.as_ref().map(|v| v.generation()) {
            let kernel = convolution::prepare(self.instruments.impulse.as_deref(), self.audio_sample_rate);
            self.send_audio(AudioCommand::SetConvolution(kernel));
        }
        mixer_ui::draw(ui, &mut self.lane_mix, &self.lane_patches, &lane_meters, &mut self.instruments.mixer_drive.lanes);
        let lane = self.cursor.lane;
        ui.horizontal_wrapped(|ui| {
            for (tap, name) in [(probes::FX, "FX return"), (probes::AUX, "AUX return"), (probes::MASTER, "Master")] {
                ui.vertical(|ui| {
                    ui.strong(name);
                    probe_ui::meter(ui, self.probe_snapshot.mix[tap].as_ref(), tap == probes::MASTER);
                });
            }
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.probe_master_selected, true, "Master");
            ui.selectable_value(&mut self.probe_master_selected, false, format!("Lane {}", lane + 1));
        });
        let (tap, eq) = if self.probe_master_selected {
            (probes::MASTER, &mut self.instruments.mixer_eq.master)
        } else {
            (lane, &mut self.instruments.mixer_eq.lanes[lane])
        };
        if probe_ui::spectrum_eq(ui, eq, self.probe_snapshot.mix[tap].as_ref(), if self.probe_snapshot.rate == 0 { 48_000 } else { self.probe_snapshot.rate }) {
            self.send_audio(AudioCommand::SetMixerEq(self.instruments.mixer_eq));
        }
        ui.collapsing("Master Drive", |ui| drive_ui::draw(ui, &mut self.instruments.mixer_drive.master));
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Lane {} insert", lane + 1));
            self.splice_ui.button(ui, lane, &self.instruments.splice);
        });
        if mixer_ui::draw_lane_insert(ui, lane, &mut self.instruments.lane_inserts[lane]) {
            let insert = self.instruments.lane_inserts[lane];
            self.send_audio(AudioCommand::SetLaneInsert { lane, insert });
        }
        if mixer_ui::draw_lane_sweep(ui, lane, &mut self.instruments.lane_sweeps[lane]) {
            self.send_audio(AudioCommand::SetLaneSweeps(self.instruments.lane_sweeps));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Master delay send");
            let mut percent = self.master_send * 100.0;
            if ui
                .add(
                    egui::DragValue::new(&mut percent)
                        .range(0.0..=100.0)
                        .speed(0.5)
                        .suffix("%"),
                )
                .changed()
                && percent.is_finite()
            {
                self.master_send = (percent / 100.0).clamp(0.0, 1.0);
                self.send_audio(AudioCommand::SetMasterSend(self.master_send));
            }
        });
        if master_ui::draw_delay_mode(ui, &mut self.delay_mode) {
            self.send_audio(AudioCommand::SetDelayMode(self.delay_mode));
        }
        ui.add_space(4.0);
        if ui.available_width() >= 450.0 {
            ui.columns(2, |cols| {
                if master_ui::draw_bender(&mut cols[0], &mut self.bender_params) {
                    self.send_audio(AudioCommand::SetBenderParams(self.bender_params));
                }
                if master_ui::draw_echo(&mut cols[1], &mut self.instruments.echo, self.echo_timing, self.bpm) {
                    self.send_audio(AudioCommand::SetEchoParams(self.instruments.echo));
                }
                cols[1].collapsing("Echo feedback Drive", |ui| drive_ui::draw(ui, &mut self.instruments.mixer_drive.echo));
            });
        } else {
            if master_ui::draw_bender(ui, &mut self.bender_params) {
                self.send_audio(AudioCommand::SetBenderParams(self.bender_params));
            }
            if master_ui::draw_echo(ui, &mut self.instruments.echo, self.echo_timing, self.bpm) {
                self.send_audio(AudioCommand::SetEchoParams(self.instruments.echo));
            }
            ui.collapsing("Echo feedback Drive", |ui| drive_ui::draw(ui, &mut self.instruments.mixer_drive.echo));
        }
        if self.instruments.mixer_drive != drive_before {
            self.send_audio(AudioCommand::SetMixerDrive(self.instruments.mixer_drive));
        }
    }

    fn draw_routing_deck(&mut self, ui: &mut egui::Ui) {
        let (lane, row, pattern) = (self.cursor.lane, self.cursor.row, self.selected_pattern);
        ui.heading(format!("Lane {} routing", lane + 1));
        self.draw_signal_trace(ui, lane);
        let patch = &self.lane_patches[lane];
        let lock = &self.patterns[pattern].lanes[lane][row].lock;
        let step_machine = MachineKind::from_patch_and_lock(patch, lock);
        ui.label(format!(
            "Patch {} · Step {pattern:02X}/{row:02X} {}",
            patch.machine.short_name(),
            step_machine.short_name(),
        ));
        let allow_lane_source = [patch.machine, step_machine].contains(&MachineKind::VastFunSynth);
        let mut routing = self.instruments.routing;
        rack_ui::draw_routing(
            ui,
            &mut routing,
            lane,
            allow_lane_source,
            self.instruments.take.is_some(),
            self.routed_byte,
            self.instruments.shader_bus.route.lane.is_some(),
            self.rack_panel.routing_error,
        );
        if routing != self.instruments.routing {
            self.rack_panel.routing_error = routing.render_order().is_none();
            if !self.rack_panel.routing_error {
                self.instruments.routing = routing;
                self.send_audio(AudioCommand::SetRackRouting(routing));
            }
        }
        if self.instruments.shader_bus.route.lane == Some(lane as u8) {
            let input = self
                .latest_shader
                .request
                .map_or("—".into(), |req| format!("{:02X}", req.word));
            let byte = self
                .latest_shader
                .latched
                .map_or("—".into(), |reply| format!("{:02X}", reply.word));
            ui.monospace(format!("Shader {input} → {byte} · OT2 FramePos"))
                .on_hover_text("Set the return and its probes in Scene (F6).");
        }
    }

    fn draw_samples_deck(&mut self, ui: &mut egui::Ui, hovering_wav: bool) -> Vec<BankAction> {
        let bank_actions = if self.show_kit {
            Vec::new()
        } else {
            self.draw_bank_destination(ui);
            if self.lane_patches[self.cursor.lane].machine == MachineKind::VarSampler {
                self.draw_lane_preview(ui, self.cursor.lane);
            }
            self.sampler_ui.draw(ui, hovering_wav)
        };
        let selected = self.show_kit.then_some(self.kit_ui.slot);
        let capture_action = ui.add_enabled_ui(!self.capture_review.has_pending(), |ui| {
            self.rack_panel.draw_capture(
                ui,
                self.instruments.take.as_deref(),
                self._audio_stream.is_some(),
                self.capture_port.busy(),
                self.playing,
                if self.capture_port.busy() { self.capture_kit_slot } else { selected },
            )
        }).inner;
        match capture_action {
            Some(rack_ui::CaptureAction::Arm(source, beats)) => {
                if self.capture_port.request(self.project_generation, source, beats, self.rack_panel.timing) {
                    self.capture_kit_slot = selected;
                    self.capture_review.arm(self.project_generation, source, selected, &self.instruments);
                    self.rack_panel.status = "";
                    self.rack_panel.stage = capture::Stage::Armed;
                    self.rack_panel.beats_left = None;
                    self.send_audio(AudioCommand::ArmCapture);
                }
            }
            Some(rack_ui::CaptureAction::Cancel) => self.send_audio(AudioCommand::CancelCapture),
            None => {}
        }
        if let Some(action) = self.capture_review.draw(ui, self._audio_stream.is_some()) {
            self.apply_capture_review(action);
        }
        ui.separator();
        if self.show_kit {
            let sounding = self.kit_sounding[self.cursor.lane];
            self.kit_ui.sounding = std::array::from_fn(|slot| sounding & (1 << slot) != 0);
            let edits = self.kit_ui.draw(ui, &mut self.instruments.kit, self.cursor.lane,
                self.instruments.take.is_some(), self.capture_port.busy(), self._audio_stream.is_some());
            if edits.samples {
                self.publish_kit();
            } else if edits.controls {
                self.send_audio(AudioCommand::SetKitControls {
                    params: self.instruments.kit.params, lanes: self.instruments.kit.lanes,
                });
            }
            if edits.audition {
                let slot = self.kit_ui.slot;
                if let Some(sample) = self.instruments.kit.samples[slot].clone() {
                    let request = rework_ui::kit_audition(sample, self.instruments.kit.params[slot]);
                    self.send_audio(AudioCommand::Audition(Arc::new(request)));
                }
            }
            if edits.use_capture {
                if let Some(take) = &self.instruments.take {
                    match self.instruments.kit.capture_into(self.kit_ui.slot, take) {
                        Ok(()) => {
                            self.kit_ui.status = "Take copied into slot as mono (L + R) / 2".into();
                            self.publish_kit();
                        }
                        Err(error) => self.kit_ui.status = error,
                    }
                }
            }
        }
        let rework = self.rework.draw(
            ui, self.project_generation, &self.instruments, self.kit_ui.slot, self._audio_stream.is_some(),
        );
        if let Some(request) = rework.audition {
            self.send_audio(AudioCommand::Audition(Arc::new(request)));
        }
        if rework.commit && self.rework.commit(self.project_generation, &mut self.instruments) {
            match self.rework.target() {
                rework_ui::Target::Take => {
                    if let Some(take) = &self.instruments.take {
                        self.send_audio(AudioCommand::InstallTake(take.clone()));
                    }
                }
                rework_ui::Target::Kit(_) => self.publish_kit(),
            }
        }
        bank_actions
    }

    fn apply_capture_review(&mut self, action: capture_review::Action) {
        use capture_review::{Action, Target};
        match action {
            Action::Audition(request) => self.send_audio(AudioCommand::Audition(Arc::new(request))),
            Action::Stop => self.send_audio(AudioCommand::StopAudition),
            Action::Keep => {
                if let Some(target) = self.capture_review.keep(self.project_generation, &mut self.instruments) {
                    match target {
                        Target::Stereo => {
                            if let Some(take) = self.instruments.take.clone() {
                                self.send_audio(AudioCommand::InstallTake(take));
                            }
                            self.rack_panel.status = "Stereo capture kept";
                        }
                        Target::Kit(slot) => {
                            self.publish_kit();
                            self.kit_ui.status = format!("Capture saved to Slot {}", slot + 1);
                            self.rack_panel.status = "Kit capture kept";
                        }
                    }
                    self.send_audio(AudioCommand::StopAudition);
                }
            }
            Action::Discard => {
                self.capture_review.discard();
                self.rack_panel.status = "Capture discarded";
                self.send_audio(AudioCommand::StopAudition);
            }
        }
    }

    #[cfg(target_os = "android")]
    fn request_android_file(&mut self, kind: android_files::Kind, ctx: &egui::Context) {
        self.launch_android_file(kind, None, ctx);
    }

    #[cfg(target_os = "android")]
    fn launch_android_file(
        &mut self,
        kind: android_files::Kind,
        stage: Option<export::MobileStage>,
        ctx: &egui::Context,
    ) {
        let Some(files) = self.android_files.as_ref() else { return };
        if files.pending() || files.recovering() {
            return;
        }
        let project = self.project_snapshot();
        if let Some(files) = self.android_files.as_mut() {
            if let Err(error) = files.launch(kind, project, stage, ctx) {
                files.status = error;
            }
        }
    }

    #[cfg(target_os = "android")]
    fn resolve_android_recovery(&mut self, restore: bool) {
        let Some(files) = self.android_files.as_mut() else { return };
        if !files.recovering() { return; }
        let snapshot = if restore {
            match files.recover_project() {
                Ok(project) => Some(project),
                Err(error) => { files.status = error; return; }
            }
        } else {
            None
        };
        match files.clear_recovery() {
            Ok(()) => files.status = if restore { "Recovered pre-picker project." } else { "Recovery copy dismissed." }.into(),
            Err(error) => { files.status = error; return; }
        }
        if let Some(project) = snapshot {
            self.install_project(project);
        }
    }

    #[cfg(target_os = "android")]
    fn poll_android_files(&mut self, ctx: &egui::Context) {
        use android_files::{Kind, Reply};
        let Some((kind, reply)) = self.android_files.as_mut().and_then(|files| files.poll(ctx)) else { return };
        let status = match (kind, reply) {
            (Kind::Wav, Reply::File(path, name)) => {
                self.visual_sampler.load(path, Some(name), true, ctx);
                "WAV selected.".into()
            }
            (Kind::Open, Reply::File(path, _)) => {
                let result = project::load(&path);
                let _ = std::fs::remove_file(path);
                match result {
                    Ok(project) => {
                        self.install_project(project);
                        "Opened project.".into()
                    }
                    Err(error) => error,
                }
            }
            (Kind::ExportWav, Reply::Saved) => "Master WAV saved in Android Files.".into(),
            (Kind::ExportFolder, Reply::Saved) => "WAV bundle saved in a new Leviathan export folder.".into(),
            (_, Reply::Saved) => "Saved a project copy.".into(),
            (_, Reply::Cancelled) => "Files closed without changes.".into(),
            (_, Reply::Failed(error)) => error,
            (_, Reply::File(path, _)) => {
                let _ = std::fs::remove_file(path);
                "Unexpected file result.".into()
            }
        };
        let files = self.android_files.as_mut().unwrap();
        files.status = status;
        files.finish();
    }

    fn draw_visual_sampler(&mut self, ui: &mut egui::Ui) {
        let actions = self.visual_sampler.draw(
            ui, &self.instruments.kit, self._audio_stream.is_some(), self.split_undo.is_some(),
        );
        if let Some(request) = actions.audio {
            match request {
                Some(request) => self.send_audio(AudioCommand::Audition(Arc::new(request))),
                None => self.send_audio(AudioCommand::StopAudition),
            }
        }
        #[cfg(target_os = "android")]
        if actions.open {
            self.request_android_file(android_files::Kind::Wav, ui.ctx());
        }
        if let Some(first) = actions.commit {
            self.visual_sampler.status = match self.commit_visual_split(first) {
                Ok(()) => "Slices copied to OtisKit. Select a slot and Enter hit on an OtisKit lane.".into(),
                Err(error) => error,
            };
        }
        if actions.undo {
            self.visual_sampler.status = match self.undo_visual_split() {
                Ok(()) => "Restored kit before the split.".into(),
                Err(error) => error,
            };
        }
        let slot = self.visual_sampler.lane_slot;
        if actions.hear_slot {
            if let Some(sample) = self.instruments.kit.samples[slot].clone() {
                let request = rework_ui::kit_audition(sample, self.instruments.kit.params[slot]);
                self.send_audio(AudioCommand::Audition(Arc::new(request)));
            }
        }
        if actions.enter {
            self.visual_sampler.status = match self.enter_visual_hit(slot) {
                Ok(()) => {
                    editing_history::set_scope(ui.ctx(), editing_history::Scope::Pattern);
                    format!("Entered slot {}.", slot + 1)
                }
                Err(error) => error,
            };
        }
    }

    fn commit_visual_split(&mut self, first: usize) -> Result<(), String> {
        let next = self.visual_sampler.make_kit(&self.instruments.kit, first)?;
        let mut check = self.project_snapshot();
        check.instruments.kit = next.clone();
        // Validate the real serialized budget before modifying UI/audio state.
        project::encode(check)?;
        let previous = std::mem::replace(&mut self.instruments.kit, next.clone());
        self.split_undo = Some((previous, next));
        self.publish_kit();
        Ok(())
    }

    fn undo_visual_split(&mut self) -> Result<(), String> {
        let (before, after) = self.split_undo.as_ref().ok_or("No sampler split to undo.")?;
        let kit = &self.instruments.kit;
        if kit.params != after.params || kit.lanes != after.lanes || kit.expanded != after.expanded ||
            !kit.samples.iter().zip(&after.samples).all(|(a, b)|
                a.as_ref().map(|s| s.generation()) == b.as_ref().map(|s| s.generation()))
        {
            self.split_undo = None;
            return Err("The kit changed after the split; undo would discard later edits.".into());
        }
        self.instruments.kit = before.clone();
        self.split_undo = None;
        self.publish_kit();
        Ok(())
    }

    fn enter_visual_hit(&mut self, slot: usize) -> Result<(), String> {
        let (pattern, lane, row) = (self.selected_pattern, self.cursor.lane, self.cursor.row);
        let cells = &mut self.patterns[pattern];
        if row >= cells.length || cells.lanes[lane][row].active {
            return Err("Select an empty step inside the active pattern.".into());
        }
        if self.instruments.kit.samples.get(slot).and_then(Option::as_ref).is_none() {
            return Err("Choose a filled kit slot.".into());
        }
        let patch = self.lane_patches[lane];
        if patch.machine != MachineKind::OtisKit || self.instruments.kit.lanes[lane].bytebus {
            return Err("Select a note-addressed OtisKit lane in Voice / Trig or Grid.".into());
        }
        let config = EngineConfig::default();
        let midi = leviathan_dsp::otis_kit::note_for_kit_slot(
            slot, patch.params[0], config.pitch_zero, config.key_offset, self.instruments.kit.slot_count(),
        ).ok_or("No native-pitch note for the selected slot.")?;
        let cell = NoteCell { active: true, midi, velocity: 100, ..NoteCell::default() };
        self.histories[pattern].record_before_edit(cells);
        cells.lanes[lane][row] = cell;
        let next_row = (row + self.cursor.edit_step) % cells.length;
        self.cursor.select(lane, next_row, SubColumn::Note, false);
        self.cursor.moved_this_frame = true;
        self.send_audio(AudioCommand::SetCell { pattern, lane, row, cell });
        self.preview_entered_note(lane, cell);
        Ok(())
    }

    fn preview_entered_note(&mut self, lane: usize, cell: NoteCell) {
        if self.preview_edits && !self.playing && self.offline_player.is_none() {
            // The worker also checks transport state when it receives this command.
            self.send_audio(AudioCommand::PreviewStep { lane, cell });
        }
    }

    fn can_audition_step(&self) -> bool {
        let pattern = &self.patterns[self.selected_pattern];
        let cell = pattern.lanes[self.cursor.lane][self.cursor.row];
        !self.playing && self.offline_player.is_none()
            && self.cursor.row < pattern.length && cell.active && !cell.air
    }

    fn audition_selected_step(&mut self) {
        if self.can_audition_step() {
            let cell = self.patterns[self.selected_pattern].lanes[self.cursor.lane][self.cursor.row];
            self.send_audio(AudioCommand::PreviewStep { lane: self.cursor.lane, cell });
        }
    }

    fn publish_kit(&mut self) {
        self.send_audio(AudioCommand::SetKit(Arc::new(self.instruments.kit.clone())));
    }

    fn draw_visual_run_mode(&mut self, ui: &mut egui::Ui) {
        use leviathan_core::control::RunMode;
        let previous = self.instruments.visual_mode;
        ui.horizontal_wrapped(|ui| {
            ui.label("Visual clock");
            ui.selectable_value(&mut self.instruments.visual_mode, RunMode::Free, "Free running");
            ui.selectable_value(&mut self.instruments.visual_mode, RunMode::Composition, "Composition");
        });
        if previous != self.instruments.visual_mode {
            self.send_audio(AudioCommand::SetVisualMode(self.instruments.visual_mode));
        }
        if self.instruments.visual_mode == RunMode::Composition {
            ui.small("Follows audio transport at 60 simulation steps per second. Pause holds the field; Restart clears its history.");
            if self._audio_stream.is_none() { ui.colored_label(ui_style::ACCENT_AMBER, "Start audio to use the composition clock."); }
        }
        if let Some(status) = self.viewport.timeline_status() {
            ui.colored_label(ui_style::ACCENT_AMBER, status);
        }
    }

    fn draw_scene_deck(
        &mut self,
        ui: &mut egui::Ui,
        preview: egui::TextureId,
        hovering_wgsl: bool,
    ) {
        ui.heading("Feedback");
        let width = ui.available_width();
        let field = ui.add(crate::gpu_view::picture(preview, egui::vec2(width, width * 9.0 / 16.0)));
        let field_rect = field.rect;
        if self.instruments.shader_bus.route.lane.is_some() {
            let accepted = self.latest_shader.latched;
            let rotation =
                accepted.map_or(self.instruments.shader_bus.rotation, |reply| reply.rotation);
            let centre = accepted.map_or_else(
                || self.instruments.shader_bus.keying().centre_norm(),
                |reply| reply.request.centre.map(|c| f32::from(c) / 65535.0),
            );
            let painter = ui.painter_at(field_rect);
            use shader_bus::image_control::Source;
            let source = self.instruments.shader_bus.mapping.source;
            if source == Source::Wedges {
                luma_keyer_ui::paint_wedges(&painter, field_rect, centre, rotation, accepted.map(|reply| reply.word));
                field.on_hover_text("Each numbered wedge is one bit of the last latched return. Lit wedges are set.");
            } else if let Some(region) = source.region() {
                let pivot = field_rect.min + field_rect.size() * egui::vec2(centre[0], centre[1]);
                let corner = egui::pos2(
                    if region % 2 == 0 { field_rect.left() } else { field_rect.right() },
                    if region < 2 { field_rect.top() } else { field_rect.bottom() },
                );
                painter.rect_stroke(egui::Rect::from_two_pos(pivot, corner), 0.,
                    egui::Stroke::new(1.5_f32, ui_style::ACCENT_AMBER), egui::StrokeKind::Inside);
                field.on_hover_text("Outlined area feeds the held brightness byte.");
            }
        }
        if let Some(opt) = self.viewport.optical_scan_config() {
            let painter = ui.painter_at(field_rect);
            if matches!(
                opt.mode,
                leviathan_gpu::optical::OpticalScanMode::Slit | leviathan_gpu::optical::OpticalScanMode::Hybrid
            ) {
                let slit_stroke = egui::Stroke::new(
                    1.25_f32,
                    egui::Color32::from_rgba_unmultiplied(240, 178, 72, 185),
                );
                let u_l = (opt.slit_x - opt.slit_spread).clamp(0.0, 1.0);
                let u_r = (opt.slit_x + opt.slit_spread).clamp(0.0, 1.0);
                for u in [u_l, u_r] {
                    let x = field_rect.left() + u * field_rect.width();
                    painter.line_segment(
                        [
                            egui::pos2(x, field_rect.top()),
                            egui::pos2(x, field_rect.bottom()),
                        ],
                        slit_stroke,
                    );
                }
            }
            if matches!(
                opt.mode,
                leviathan_gpu::optical::OpticalScanMode::ContourXY | leviathan_gpu::optical::OpticalScanMode::Hybrid
            ) {
                if let Some(scan) = self.viewport.latest_optical_scan() {
                    let count = usize::from(scan.overlay_len);
                    let dot_color = egui::Color32::from_rgba_unmultiplied(92, 232, 245, 210);
                    let beam_stroke = egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgba_unmultiplied(92, 232, 245, 115),
                    );
                    let mut prev: Option<egui::Pos2> = None;
                    for &[u, v] in &scan.overlay_xy[..count] {
                        let p = field_rect.min
                            + egui::vec2(u * field_rect.width(), v * field_rect.height());
                        if let Some(a) = prev {
                            if a.distance(p) < field_rect.width() * 0.28 {
                                painter.line_segment([a, p], beam_stroke);
                            }
                        }
                        painter.circle_filled(p, 2.0_f32, dot_color);
                        prev = Some(p);
                    }
                }
            }
        }
        self.draw_shader_bus(ui);
        self.draw_optical_reader(ui);
        ui.horizontal_wrapped(|ui| {
            let mut reactive = self.instruments.audio_reactive;
            if ui
                .checkbox(&mut reactive, "Audio-reactive shader (@group(1) @binding(1))")
                .on_hover_text("Enable block-rate master level, 3-band energy (250 Hz / 4 kHz), and onset AudioUniforms")
                .changed()
            {
                self.instruments.audio_reactive = reactive;
                if !reactive {
                    self.latest_analysis = leviathan_dsp::AudioAnalysis::default();
                }
                self.send_audio(AudioCommand::SetAudioReactive(reactive));
            }
            if self.instruments.audio_reactive {
                let a = self.latest_analysis;
                ui.monospace(format!(
                    "Lvl {:.2} · Lo {:.2} · Mid {:.2} · Hi {:.2} · On {:.2}",
                    a.level, a.low, a.mid, a.high, a.onset
                ));
            }
        });
        ui.small(self.viewport.status_label());
        ui.monospace(format!(
            "Z {:.2} V · Roll {:+.2} V · Feedback {:.2} V",
            self.latest_cv.z_v, self.latest_cv.roll_v, self.latest_cv.feedback_v
        ));
        self.viewport.graph_controls(ui, &mut self.instruments.visual_graph);
        #[cfg(not(target_os="android"))]
        ui.toggle_value(&mut self.viewport.projector, "Projector")
            .on_hover_text("Drag to another display. Double-click for fullscreen, Esc to close.");
        self.viewport.draw_shader_controls(ui, hovering_wgsl);
        ui.separator();
        let (pattern, row) = (self.selected_pattern, self.cursor.row);
        if let Some(automation) =
            inspector_ui::draw_automation(ui, row, self.patterns[pattern].automation[row])
        {
            self.record_inspector_undo_once(ui.ctx(), pattern);
            self.patterns[pattern].automation[row] = automation;
            self.send_audio(AudioCommand::SetAutomation {
                pattern,
                row,
                automation,
            });
        }
    }

    fn draw_optical_reader(&mut self, ui: &mut egui::Ui) {
        let opt = &mut self.instruments.optical_reader;
        let previous = *opt;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut opt.enabled, "Optical Visual → Audio")
                .on_hover_text(
                    "Scan the live WGSL feedback viewport back into stereo audio (closes the A/V feedback loop via audio_tex).",
                );
            if opt.enabled {
                egui::ComboBox::from_id_salt("optical_reader_mode")
                    .selected_text(opt.mode.label())
                    .show_ui(ui, |ui| {
                        for mode in project::OpticalReaderMode::ALL {
                            ui.selectable_value(&mut opt.mode, mode, mode.label());
                        }
                    });
            }
        });
        if opt.enabled {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::DragValue::new(&mut opt.gain)
                        .speed(0.01)
                        .range(0.0_f32..=1.0_f32)
                        .prefix("Gain ")
                        .fixed_decimals(2),
                );
                ui.add(
                    egui::DragValue::new(&mut opt.scan_hz)
                        .speed(1.0)
                        .range(20.0_f32..=440.0_f32)
                        .prefix("Scan ")
                        .suffix(" Hz")
                        .fixed_decimals(0),
                );
                ui.add(
                    egui::DragValue::new(&mut opt.tone_hz)
                        .speed(25.0)
                        .range(250.0_f32..=8_000.0_f32)
                        .prefix("Tone ")
                        .suffix(" Hz")
                        .fixed_decimals(0),
                );
            });
            ui.horizontal_wrapped(|ui| {
                if matches!(
                    opt.mode,
                    project::OpticalReaderMode::Slit | project::OpticalReaderMode::Hybrid
                ) {
                    ui.add(
                        egui::DragValue::new(&mut opt.slit_x)
                            .speed(0.005)
                            .range(0.0_f32..=1.0_f32)
                            .prefix("Slit X ")
                            .fixed_decimals(2),
                    );
                    ui.add(
                        egui::DragValue::new(&mut opt.slit_spread)
                            .speed(0.005)
                            .range(0.0_f32..=0.45_f32)
                            .prefix("Spread ")
                            .fixed_decimals(2),
                    );
                }
                if matches!(
                    opt.mode,
                    project::OpticalReaderMode::ContourXy | project::OpticalReaderMode::Hybrid
                ) {
                    ui.add(
                        egui::DragValue::new(&mut opt.threshold)
                            .speed(0.005)
                            .range(0.05_f32..=0.95_f32)
                            .prefix("Iso ")
                            .fixed_decimals(2),
                    );
                }
            });
            if let Some(scan) = self.viewport.latest_optical_scan() {
                ui.monospace(format!(
                    "Optical energy {:.0}% · contour {} pts",
                    scan.energy * 100.0,
                    scan.contour_points
                ));
            }
        }
        let updated = *opt;
        if updated != previous {
            self.send_audio(AudioCommand::SetOpticalReader(updated.to_dsp_params()));
        }
    }

    fn draw_shader_bus(&mut self, ui: &mut egui::Ui) {
        let patch = &mut self.instruments.shader_bus;
        let previous = patch.route;
        let previous_keying = patch.keying();
        let route_label = previous
            .lane
            .map_or("Off".into(), |lane| format!("Lane {}", lane + 1));
        egui::ComboBox::from_label("Shader return lane")
            .selected_text(route_label)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut patch.route.lane, None, "Off");
                for (lane, voice) in self.lane_patches.iter().enumerate() {
                    ui.selectable_value(
                        &mut patch.route.lane,
                        Some(lane as u8),
                        format!("Lane {} · {}", lane + 1, voice.machine.short_name()),
                    );
                }
            });
        // Slice 3: a lane without OT2 is allowed; the return then only feeds
        // patches reading SHADER RET.
        let patch_only = patch.route.lane.is_some_and(|lane| {
            self.lane_patches.get(usize::from(lane)).is_some_and(|voice| voice.machine != MachineKind::OtisTwin)
        });
        if patch_only {
            ui.small("Return → SHADER RET / Morph").on_hover_text(
                "This lane isn't an OT2, so nothing plays the return here. Patch Studio's SHADER RET jack still carries it.",
            );
        }
        if patch.route.lane.is_some() {
            patch.mapping.draw(ui, self.latest_shader.latched.map(|r| r.word));
            let wedges = patch.mapping.source == shader_bus::image_control::Source::Wedges;
            ui.horizontal_wrapped(|ui| {
                if wedges {
                    ui.add(egui::DragValue::new(&mut patch.rotation).range(0..=359).prefix("Probes ").suffix("°"));
                    ui.add(egui::DragValue::new(&mut patch.threshold).prefix("Threshold "))
                        .on_hover_text("A wedge sets its bit when its mean brightness reaches this level.");
                }
                ui.checkbox(&mut patch.route.feedback, "Return → Lookup")
                    .on_hover_text("Feed the held return through Lookup into the next shader step. The reset word seeds the loop.");
            });
            ui.horizontal(|ui| {
                if wedges || patch.mapping.source.region().is_some() {
                    luma_keyer_ui::centre_pad(ui, &mut patch.centre);
                }
                if wedges {
                    ui.vertical(|ui| {
                        luma_keyer_ui::hysteresis_controls(ui, &mut patch.hysteresis);
                    });
                }
            });
        }
        let route = patch.route;
        if route != previous {
            if route.lane != previous.lane {
                self.latest_shader = shader_bus::Status::default();
            }
            self.send_audio(AudioCommand::SetShaderRoute(route));
        }
        let keying = self.instruments.shader_bus.keying();
        if keying != previous_keying {
            self.send_audio(AudioCommand::SetShaderKeying(keying));
        }
        let Some(lane) = route.lane else { return };
        let input = self
            .latest_shader
            .request
            .map_or("—".into(), |req| format!("{:02X}", req.word));
        let held = self
            .latest_shader
            .latched
            .map_or("—".into(), |reply| format!("{:02X}", reply.word));
        ui.monospace(format!("In {input} · Held {held}"));
        if self.latest_shader.missed > 0 {
            ui.small(format!("{} missed pulses", self.latest_shader.missed));
        }
        if self.offline_player.is_some() {
            ui.small("Shader return uses the audio device clock.");
        }
        if ui.button("Clear field").clicked() {
            self.latest_shader.request = None;
            self.viewport.clear_feedback();
            self.send_audio(AudioCommand::ClearShaderField);
        }
        if let Some(pulses) = self.shader_recording.as_ref().map(|recording| recording.len()) {
            ui.horizontal(|ui| {
                ui.label(format!("Recording · {pulses} pulses"));
                if ui.button("Keep take").clicked() {
                    self.send_audio(AudioCommand::FinishShaderTake);
                }
            });
        } else if ui.add_enabled(self.offline_player.is_none(), egui::Button::new("Record return from start"))
            .on_hover_text("Restart the cued pattern or chain and capture the held byte on each pulse. Pause or keep the take to finish.")
            .clicked()
        {
            self.record_shader_take(lane);
        }
        if let Some(take) = &self.instruments.shader_bus.take {
            ui.small(format!(
                "WAV take · {} · Lane {} · {} pulses",
                take.target.label(),
                take.lane + 1,
                take.words.len()
            ));
        }
    }

    fn record_shader_take(&mut self, lane: u8) {
        let target = if self.latest_song.chain_entry.is_some() && !self.chain.as_slice().is_empty()
        {
            LaunchTarget::Chain
        } else {
            LaunchTarget::Pattern(self.latest_song.pattern.min(self.patterns.len() - 1))
        };
        self.set_playing(false);
        self.perform(PerformanceSource::Manual, PerformanceAction::Launch(target));
        self.perform(PerformanceSource::Manual, PerformanceAction::Reset);
        self.latest_shader = shader_bus::Status::default();
        let recording = Arc::new(shader_bus::Recorder::new(target, lane));
        self.shader_recording = Some(Arc::clone(&recording));
        self.send_audio(AudioCommand::RecordShaderTake(recording));
        self.set_playing(true);
    }

    fn record_inspector_undo_once(&mut self, ctx: &egui::Context, selected: usize) {
        editing_history::set_scope(ctx, editing_history::Scope::Pattern);
        if !self.inspector_drag_recorded {
            self.histories[selected].record_before_edit(&self.patterns[selected]);
            if ctx.input(|i| i.pointer.any_down()) {
                self.inspector_drag_recorded = true;
            }
        }
    }

    fn apply_arrangement_action(&mut self, ctx: &egui::Context, action: ArrangementAction) {
        let index = self.selected_pattern;
        match action {
            ArrangementAction::SeekSong(at, carry) => {
                if !self.chain_editable() { return; }
                let Some(entry) = self.chain.entry_overrides(at.entry) else { return; };
                let pattern = self.chain.as_slice()[at.entry] as usize;
                if at.pass >= usize::from(entry.repeats) || at.row >= self.patterns[pattern].length { return; }
                self.send_audio(AudioCommand::SeekSong { at, carry });
                self.perform(PerformanceSource::Manual, PerformanceAction::Play(true));
            }
            ArrangementAction::Audition(first, end) => {
                if !self.chain_editable() || first > end.unwrap_or(first)
                    || end.unwrap_or(first) >= self.chain.as_slice().len() { return; }
                self.send_audio(AudioCommand::CueEntry { first, end });
                self.perform(PerformanceSource::Manual, PerformanceAction::Play(true));
            }
            ArrangementAction::ReleaseSection => self.send_audio(AudioCommand::ReleaseSection),
            ArrangementAction::Controls(id) => {
                self.follow_playback = false;
                self.select_pattern(id);
                self.control_lanes_ui.open = true;
            }
            ArrangementAction::EditChain(edit) => self.apply_chain_edit(ctx, edit),
            ArrangementAction::ChainHistory(action) => self.step_chain_history(action),
            ArrangementAction::Select(index) => {
                self.follow_playback = false;
                self.select_pattern(index);
            }
            ArrangementAction::MakeUnique(entry) => self.make_unique(ctx, entry),
            ArrangementAction::OpenSongPattern(entry) => self.open_song_pattern(ctx, entry),
            ArrangementAction::AddPattern { clone } => {
                self.follow_playback = false;
                let pattern = if clone {
                    self.patterns[index].clone()
                } else {
                    Pattern::default()
                };
                let next = self.patterns.len();
                self.patterns.push(pattern);
                self.histories.push(EditHistory::default());
                self.push_full_pattern(next);
                self.select_pattern(next);
            }
            ArrangementAction::SetLength(length) => {
                self.record_inspector_undo_once(ctx, index);
                self.patterns[index].length = length;
                self.cursor.clamp_to_pattern(length);
                self.push_full_pattern(index);
            }
            ArrangementAction::SetRate(rate) => {
                editing_history::set_scope(ctx, editing_history::Scope::Pattern);
                let pattern = &mut self.patterns[index];
                self.histories[index].record_before_edit(pattern);
                pattern.rate = rate;
                self.push_full_pattern(index);
            }
            ArrangementAction::SetSwing(swing) => {
                self.record_inspector_undo_once(ctx, index);
                self.patterns[index].swing = swing;
                self.push_full_pattern(index);
            }
            ArrangementAction::Launch(target) => {
                self.perform(PerformanceSource::Manual, PerformanceAction::Launch(target));
            }
            ArrangementAction::AppendToChain => {
                self.apply_chain_edit(ctx, chain_edit::Edit::Insert { at: self.chain.as_slice().len(), pattern: index as u8 });
            }
            ArrangementAction::PopChain => {
                if let Some(at) = self.chain.as_slice().len().checked_sub(1) {
                    self.apply_chain_edit(ctx, chain_edit::Edit::Remove(at));
                }
            }
            ArrangementAction::ClearChain => {
                self.apply_chain_edit(ctx, chain_edit::Edit::Clear);
            }
            ArrangementAction::SetEntryOverrides(entry, overrides) => {
                self.apply_chain_edit(ctx, chain_edit::Edit::Overrides(entry, overrides));
            }
        }
    }

    fn chain_editable(&self) -> bool {
        !self.playing && self.applied_play_request == self.play_request
    }

    fn publish_chain_edit(&mut self) {
        self.send_audio(AudioCommand::SetChain(self.chain));
        // Re-cue while paused so a removed/moved entry cannot leave a stale
        // transport index. This does not reset DSP voices or feedback buffers.
        let target = if self.chain.as_slice().is_empty() {
            LaunchTarget::Pattern(self.selected_pattern)
        } else { LaunchTarget::Chain };
        self.perform(PerformanceSource::Manual, PerformanceAction::Launch(target));
    }

    fn apply_chain_edit(&mut self, ctx: &egui::Context, edit: chain_edit::Edit) {
        if !self.chain_editable() {
            self.chain_status = "Pause playback before editing the chain.".into();
            return;
        }
        if let chain_edit::Edit::Insert { pattern, .. } | chain_edit::Edit::Relink { pattern, .. } = edit {
            if usize::from(pattern) >= self.patterns.len() { return; }
        }
        let before = self.chain;
        if let Some(after) = edit.apply(before) {
            let label = edit.label();
            self.chain_history.observe(&before, &after, label.clone(), ctx.input(|i| i.pointer.any_down()));
            self.chain = after;
            match edit {
                chain_edit::Edit::Relink { at, .. } => self.focus_link(at),
                chain_edit::Edit::Duplicate(at) => self.timeline.focus_entry(at + 1),
                _ => {}
            }
            self.chain_status = label;
            self.publish_chain_edit();
        }
    }

    fn step_chain_history(&mut self, action: editing_history::Action) {
        if !self.chain_editable() {
            self.chain_status = "Pause playback before using chain undo / redo.".into();
            return;
        }
        let previous = self.chain;
        let label = match action {
            editing_history::Action::Undo => self.chain_history.undo(&mut self.chain),
            editing_history::Action::Redo => self.chain_history.redo(&mut self.chain),
        };
        if let Some(label) = label {
            let verb = if action == editing_history::Action::Undo { "Undid" } else { "Redid" };
            self.chain_status = format!("{verb}: {label}");
            if let Some(entry) = chain_edit::relinked_entry(&previous, &self.chain) {
                self.focus_link(entry);
            }
            self.publish_chain_edit();
        }
    }

    fn project_snapshot(&self) -> project::Project {
        let mut instruments = self.instruments.clone();
        instruments.extended_sampler.clone_from(&self.sampler_ui.extended);
        instruments.sampler_window = self.sampler_ui.window;
        instruments.patch_studio = self.patch_studio_ui.snapshot();
        // Only the launch project owns the external SC bridge. Never copy its
        // performance into an unrelated song opened later in this window.
        #[cfg(target_os="linux")]
        if self.sc_session == Some(self.project_generation) {
            if let Some(sc) = std::env::var_os("LEV_SC_STATE")
                .and_then(|p| std::fs::read(p).ok())
                .and_then(|b| serde_json::from_slice::<sc_snapshot::Snapshot>(&b).ok())
                .filter(|s| s.mask().is_ok()) {
                instruments.supercollider = Some(Box::new(sc));
            }
        }
        if let Some(take) = self
            .shader_recording
            .as_ref()
            .and_then(|recording| recording.snapshot())
        {
            instruments.shader_bus.take = Some(take);
        }
        project::Project {
            bpm: self.bpm,
            master_send: self.master_send,
            delay_mode: self.delay_mode,
            bender_params: self.bender_params,
            lane_mix: self.lane_mix.clone(),
            lane_patches: self.lane_patches,
            patterns: project::copy_pattern_bank(&self.patterns),
            selected_pattern: self.selected_pattern,
            chain: self.chain,
            samples: self.sampler_ui.samples.clone(),
            sample_regions: self.sampler_ui.regions,
            custom_shader: self.viewport.custom_shader().cloned(),
            voice_calibration: self.voice_calibration,
            instruments,
        }
    }

    fn apply_project_action(&mut self, action: ProjectAction) {
        match action {
            ProjectAction::Save(path) => {
                let result = self.patch_studio_ui.plugins.capture()
                    .and_then(|()| project::save(&path, self.project_snapshot()));
                self.project_ui.finish(path, "Saved", result);
            }
            ProjectAction::Open(path) => {
                let result = project::load(&path).map(|project| self.install_project(project));
                self.project_ui.finish(path, "Opened", result);
            }
        }
    }

    fn install_project(&mut self, mut project: project::Project) {
        // A validated replacement releases external notes immediately. Device
        // and channel choices stay visible, but a new project never arms them.
        self.midi_output.disarm();
        self.midi_output_audio_generation = None;
        self.project_generation = self.project_generation.wrapping_add(1);
        self.visual_sampler = visual_sampler::VisualSampler::default();
        self.split_undo = None;
        self.patch_studio_ui.restore(&project.instruments.patch_studio);
        self.patch_studio_ui.reserve_control_targets(&project.patterns);
        project.instruments.patch_studio = self.patch_studio_ui.snapshot();
        let prepared = Arc::new(AudioProject::prepare_at_rate(
            &project, self.project_generation, self.audio_sample_rate,
        ));
        self.bpm = project.bpm;
        self.master_send = project.master_send;
        self.delay_mode = project.delay_mode;
        self.bender_params = project.bender_params;
        self.lane_mix = project.lane_mix;
        self.lane_patches = project.lane_patches;
        self.voice_calibration = project.voice_calibration;
        self.instruments = project.instruments;
        self.cz_ui.reset();
        self.opm_ui.reset();
        self.jungle_ui.reset();
        self.splice_ui.reset();
        self.droid_memory_ui.reset();
        self.esq1_ui.reset();
        self.ion_ui.reset();
        self.droid_memory_seconds = [0.0; NUM_LANES];
        self.perc_ui.reset();
        self.rack_panel.status = "";
        self.kit_ui.status.clear();
        self.kit_sounding = [0; NUM_LANES];
        self.clips_sounding = Default::default();
        self.rework.reset();
        self.echo_timing = Default::default();
        self.capture_kit_slot = None;
        self.capture_review.reset();
        self.rack_panel.stage = capture::Stage::Idle;
        self.rack_panel.beats_left = None;
        self.rack_panel.timing = None;
        self.rack_panel.routing_error = false;
        self.routed_byte = None;
        self.latest_shader = shader_bus::Status::default();
        self.latest_patch_tel = Default::default();
        self.patch_studio_ui.cable_monitor = Default::default();
        self.effective_morph = self.instruments.performance_morph.live_morph;
        self.effective_optical = self.instruments.optical_reader;
        self.latest_analysis = leviathan_dsp::AudioAnalysis::default();
        self.shader_recording = None;
        self.master_meters = MasterMeters::default();
        self.ir_editor = Default::default();
        self.bus_meters = Default::default();
        self.histories = (0..project.patterns.len())
            .map(|_| EditHistory::default())
            .collect();
        self.patterns = project.patterns;
        self.selected_pattern = project.selected_pattern;
        self.take = Default::default();
        self.offline_pass = Default::default();
        self.gesture = None;
        self.chain = project.chain;
        self.chain_history = editing_history::History::default();
        self.chain_status.clear();
        self.timeline = Default::default();
        self.sampler_ui
            .restore(project.samples, project.sample_regions, self.instruments.extended_sampler.clone(), self.instruments.sampler_window);
        self.viewport.restore_graph(self.instruments.visual_graph.as_deref().cloned());
        self.viewport.restore_custom_shader(project.custom_shader);
        self.playing = false;
        self.midi.observer.disarm();
        self.midi.reset_performance_input();
        self.midi.record_armed = false;
        self.midi.events.discard_pending();
        self.fill_active = false;
        #[cfg(target_os = "android")]
        {
            self.touch_fill = tablet_ui::TouchFill::default();
            self.tablet_scrub.end_drag();
        }
        self.inspector_drag_recorded = false;
        self.cursor = TrackerCursor::default();
        self.control_editor = Default::default();
        self.latest_cv = CvFrame::default();
        self.latest_scope = leviathan_gpu::AudioScopeSnapshot::default();
        self.offline_clock = None;
        self.transport_position = (0.0, 0);
        self.followed_row = None;
        self.latest_song = SongStatus {
            pattern: self.selected_pattern,
            ..SongStatus::default()
        };
        self.send_audio(AudioCommand::ReplaceProject(prepared));
    }

    fn editor_input_blocked(&self, ctx: &egui::Context) -> bool {
        // egui 0.31 menus keep BarState separately from Memory::popup.
        self.project_ui.dialog_open()
            || self.export_ui.dialog_open()
            || self.heavy_ui.dialog_open()
            || (cfg!(not(target_os = "android")) && {
                #[cfg(not(target_os = "android"))]
                { self.mastering_ui.open || self.album_ui.open }
                #[cfg(target_os = "android")]
                { false }
            })
            || ctx.memory(|memory| memory.any_popup_open())
            || self.project_ui.menu_open(ctx)
            || self.patch_studio_ui.menu_open(ctx)
            || (self.deck == Deck::Song && session_ui::song_menu_open(ctx))
            || self.menu_bar_ids.iter().flatten()
                .any(|id| egui::menu::BarState::load(ctx, *id).is_some())
    }
}

impl Drop for LeviathanApp {
    fn drop(&mut self) {
        // The producer can hold shared output state on the audio callback.
        // Stop that callback before joining/dropping the UI-owned controller.
        drop(self._audio_stream.take());
        self.midi_output.shutdown();
    }
}

impl eframe::App for LeviathanApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let blocked = self.editor_input_blocked(ctx)
            || (self.deck == Deck::Samples && self.show_waveform);
        self.tracker_focus.route_navigation(ctx, input, blocked);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "linux")]
        self.display_fit.update(ctx);
        self.midi_output.poll(ctx, self._audio_stream.is_some(), self.midi.follow_clock);
        self.tracker_focus.deliver_navigation(ctx);
        self.chain_history.begin_frame(ctx);
        self.histories[self.selected_pattern].begin_control_frame(ctx);
        #[cfg(target_os = "android")]
        if let Some(system_bars) = &mut self.system_bars {
            system_bars.update(ctx).reserve(ctx);
        }
        #[cfg(test)]
        if let Some(system_bars) = self.simulated_system_bars {
            system_bars.reserve(ctx);
        }

        #[cfg(target_os = "android")]
        self.poll_android_files(ctx);
        let running = self._audio_stream.is_some();
        self.patch_studio_ui.plugins.transport(&self.latest_cv);
        for command in self.patch_studio_ui.poll_plugins(ctx, self.audio_sample_rate, running) {
            self.send_audio(command);
        }
        self.audio.flush();
        self.poll_probes(ctx);
        self.export_ui.poll(ctx);
        self.heavy_ui.poll(ctx);
        #[cfg(not(target_os = "android"))]
        self.mastering_ui.poll(ctx);
        #[cfg(not(target_os = "android"))]
        self.album_ui.poll(ctx);
        #[cfg(target_os = "android")]
        if self.android_files.as_ref().is_some_and(|files| !files.pending() && !files.recovering()) {
            if let Some(stage) = self.export_ui.take_rendered() {
                let kind = if stage.is_bundle() {
                    android_files::Kind::ExportFolder
                } else {
                    android_files::Kind::ExportWav
                };
                self.launch_android_file(kind, Some(stage), ctx);
            }
        }
        let mut bus_peaks = [MasterPeaks::default(); leviathan_dsp::buses::STRIPS];
        let mut peaks = MasterPeaks::default();
        let mut visual_gates = [0.0_f32; NUM_LANES];
        let cable_time = ctx.input(|i| i.time);
        let telemetry_generation = self.project_generation;
        while let Ok(telemetry) = self.tel_rx.pop() {
            if telemetry.generation == self.project_generation {
                self.midi_output_audio_generation = Some(telemetry.generation);
                self.audio_render_health = telemetry.render_health;
                if telemetry.play_request == self.play_request {
                    self.playing = telemetry.playing;
                    self.applied_play_request = telemetry.play_request;
                }
                if telemetry.cv.gate_v != self.latest_cv.gate_v || telemetry.cv.retrigger_mask != 0
                {
                    self.sound_link.emit_frame(&telemetry.cv, telemetry.playing);
                }
                for (peak, gate) in visual_gates.iter_mut().zip(telemetry.cv.gate_v) {
                    *peak = peak.max(gate);
                }
                self.muse_lights=telemetry.muse_lights;
                self.latest_cv = telemetry.cv;
                self.lan_publications = telemetry.bus_publications;
                self.midi.clock_bpm = telemetry.midi_clock_bpm;
                self.latest_scope = telemetry.scope;
                self.gesture = telemetry.gesture;
                self.take.observe(telemetry.pass, telemetry.playing || telemetry.more_gestures, &self.chain);
                self.latest_song = telemetry.song;
                self.rack_panel.stage = telemetry.capture_stage;
                self.rack_panel.beats_left = telemetry.capture_beats_left;
                self.rack_panel.timing = telemetry.capture_timing;
                self.transport_position = telemetry.transport_position;
                self.routed_byte = telemetry.routed_byte;
                self.latest_shader = telemetry.shader;
                self.latest_patch_tel = telemetry.patch;
                self.patch_studio_ui.cable_monitor.receive(telemetry.cables, cable_time);
                self.droid_memory_seconds = telemetry.droid_memory_seconds;
                self.effective_morph = telemetry.effective_morph;
                self.effective_optical = telemetry.optical.into();
                self.latest_analysis = telemetry.analysis;
                self.echo_timing = telemetry.echo_timing;
                self.kit_sounding = telemetry.kit_sounding;
                self.clips_sounding = telemetry.clips_sounding;
                peaks.merge(telemetry.master);
                for (peak, output) in bus_peaks.iter_mut().zip(telemetry.bus_peaks) {
                    peak.merge(MasterPeaks { output, clipped: output.map(|v| v > 1.) });
                }
            }
        }
        if self
            .shader_recording
            .as_ref()
            .is_some_and(|recording| recording.is_done())
        {
            if let Some(take) = self
                .shader_recording
                .take()
                .and_then(|recording| recording.snapshot())
            {
                self.instruments.shader_bus.take = Some(take);
            }
        }
        // Isolated JACK smoke test uses the same capture commands as the rack.
        #[cfg(all(target_os="linux", debug_assertions))]
        if let Some((path, armed)) = sc_lane::test_capture() {
            if std::env::var_os("LEV_SC_SAVE_TEST").is_some() && path.with_file_name("motion.ready").exists() {
                let saved = path.with_file_name("motion.leviathan.json");
                if !saved.exists() && self.patch_studio_ui.plugins.motion_finished() {
                    self.patch_studio_ui.plugins.capture().expect("capture CLAP test state");
                    // The harness puts the encoded copy beside the original song.
                    let bytes = project::encode(self.project_snapshot()).expect("encode motion take");
                    std::fs::write(saved, bytes).expect("save isolated motion take");
                }
            }
            if !armed.load(std::sync::atomic::Ordering::Relaxed) && self.latest_cv.beat >= 6.0 && self.rack_panel.timing.is_some() {
                let tap = if std::env::var("LEV_SC_CAPTURE_MASTER").is_ok() { leviathan_dsp::CaptureTap::Master } else { leviathan_dsp::CaptureTap::Lane(5) };
                if self.capture_port.request(self.project_generation, tap, 8, self.rack_panel.timing) {
                    self.capture_review.arm(self.project_generation, tap, None, &self.instruments);
                    self.send_audio(AudioCommand::ArmCapture);
                    armed.store(true,std::sync::atomic::Ordering::Relaxed);
                    eprintln!("SC test armed {tap:?} at beat {} for {}",self.latest_cv.beat,path.display());
                }
            }
        }
        if let Some(result) = self
            .capture_port
            .poll()
            .filter(|result| result.project == self.project_generation)
        {
            self.capture_kit_slot = None;
            self.rack_panel.status = match result.outcome {
                Outcome::Complete(rate) => {
                    #[cfg(all(target_os="linux",debug_assertions))]
                    if let Some((path, _)) = sc_lane::test_capture() {
                        let bytes: Vec<u8> = result.frames.iter().flatten().flat_map(|s|s.to_le_bytes()).collect();
                        std::fs::write(path,bytes).expect("write isolated SC capture");
                        eprintln!("SC test recorded {} frames at {rate}", result.frames.len());
                    }
                    if let Some(take) = Take::new(rate, result.frames) {
                        match self.capture_review.finish(self.project_generation, take) {
                            Ok(()) => "Review capture (F5)",
                            Err(error) => {
                                self.kit_ui.status = error;
                                "Capture could not be prepared for review"
                            }
                        }
                    } else {
                        self.capture_review.cancel();
                        "Capture had no audio frames"
                    }
                }
                Outcome::Cancelled => {
                    self.capture_review.cancel();
                    "Capture canceled"
                }
                Outcome::Full => {
                    self.capture_review.cancel();
                    "Capture exceeded 192,000 frames"
                }
                Outcome::CapacityChanged => {
                    self.capture_review.cancel();
                    "Tempo changed: capture no longer fits; previous target kept"
                }
                Outcome::TimingChanged => {
                    self.capture_review.cancel();
                    "Audio timing changed or became unavailable; previous target kept"
                }
            };
        }
        self.rework.poll(ctx, self.project_generation, &self.instruments);
        let now = ctx.input(|input| input.time);
        self.master_meters.update(peaks, now);
        for (meter, peak) in self.bus_meters.iter_mut().zip(bus_peaks) {
            meter.update(peak, now);
        }

        // Reserve Space before any toolbar can turn it into a focused-button
        // click. Buttons may keep focus after a dialog closes; text entry and
        // menus retain their own keyboard handling.
        let focused = ctx.memory(|memory| memory.focused());
        let text_has_focus = focused.is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
        let button_has_focus = focused.and_then(|id| ctx.read_response(id)).is_some_and(|response| {
            response.sense.senses_click() && !response.sense.senses_drag()
        });
        if ctx.viewport_id() == egui::ViewportId::ROOT
            && ctx.input(|input| input.focused)
            && !self.editor_input_blocked(ctx)
            && ctx.memory(|memory| memory.top_modal_layer().is_none())
            && !text_has_focus
            && (tracker_focus::owns_keyboard(ctx) || button_has_focus)
        {
            match TransportShortcut::read(ctx) {
                Some(TransportShortcut::Toggle) => self.toggle_playing(),
                Some(TransportShortcut::FromCursor) => self.play_from_cursor(),
                None => {}
            }
        }

        let (file, audio_status_open_unused) = egui::TopBottomPanel::top("master_bar")
            .frame(ui_style::panel_frame())
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    self.menu_bar_ids[0] = Some(ui.id());
                    #[cfg(not(target_os = "android"))]
                    let file = self.project_ui.toolbar_inline(ui, &mut self.export_ui, &mut self.heavy_ui);
                    #[cfg(target_os = "android")]
                    let file = {
                        let ready = self.android_files.as_ref().is_some_and(|f| !f.pending() && !f.recovering());
                        if self.android_files.as_ref().is_some_and(|f| f.recovering()) {
                            if ui.button("Restore pre-picker project").clicked() {
                                self.resolve_android_recovery(true);
                            }
                            if ui.button("Dismiss recovery").clicked() {
                                self.resolve_android_recovery(false);
                            }
                        }
                        if ui.add_enabled(ready, egui::Button::new("Open project")).clicked() {
                            self.request_android_file(android_files::Kind::Open, ui.ctx());
                        }
                        if ui.add_enabled(ready, egui::Button::new("Save a copy")).clicked() {
                            self.request_android_file(android_files::Kind::Save, ui.ctx());
                        }
                        if let Some(files) = &self.android_files {
                            if !files.status.is_empty() { ui.small(&files.status); }
                        }
                        self.export_ui.toolbar(ui, ready);
                        self.export_ui.status(ui);
                        None
                    };
                    ui.separator();
                    #[cfg(target_os = "android")]
                    if self._audio_stream.is_none() && ui.button("Enable audio").clicked() {
                        self.start_diagnostic_audio();
                    }
                    let (label, tip) = if self.playing {
                        ("Pause", "Pause transport at its current position (Space)")
                    } else {
                        ("Play", "Continue from the transport position (Space)")
                    };
                    if audio_widgets::accent_button(
                        ui,
                        label,
                        self.playing,
                        ui_style::ACCENT_EMERALD_BG,
                        ui_style::ACCENT_EMERALD,
                        ui_style::ACCENT_EMERALD,
                    )
                    .on_hover_text(tip)
                    .clicked()
                    {
                        self.toggle_playing();
                    }
                    if ui.button("From cursor")
                        .on_hover_text("Audition the edited pattern from the selected row (Shift+Space). Leaves chain playback and clears queued launches.")
                        .clicked()
                    {
                        self.play_from_cursor();
                    }
                    if ui.button("Reset").clicked() {
                        self.perform(PerformanceSource::Manual, PerformanceAction::Reset);
                    }
                    #[cfg(target_os = "android")]
                    {
                        let modal_open = self.project_ui.dialog_open()
                            || self.export_ui.dialog_open()
                            || self.heavy_ui.dialog_open();
                        let active = self.touch_fill.draw(ui, !modal_open);
                        self.set_fill(active);
                    }
                    #[cfg(not(target_os = "android"))]
                    if audio_widgets::accent_button(
                        ui,
                        "FILL",
                        self.fill_active,
                        ui_style::ACCENT_AMBER_BG,
                        ui_style::ACCENT_AMBER,
                        ui_style::ACCENT_AMBER,
                    )
                    .clicked()
                    {
                        self.set_fill(!self.fill_active);
                    }
                    ui.label(egui::RichText::new("BPM").color(ui_style::TEXT_MUTED));
                    if ui
                        .add(egui::DragValue::new(&mut self.bpm).range(40.0..=240.0).speed(0.5))
                        .changed()
                    {
                        self.send_audio(AudioCommand::SetBpm(self.bpm));
                    }
                    ui.separator();
                    if self.take.active && ui.button(egui::RichText::new("■ Take").color(ui_style::ACCENT_RED)).on_hover_text("Stop capturing pattern order").clicked() {
                        self.perform(PerformanceSource::Manual, PerformanceAction::ToggleTake);
                    }
                    self.master_meters.draw(ui, now);
                    ui.separator();
                    let follow = self.midi.follow_clock;
                    let audio_ready = self._audio_stream.is_some();
                    let midi_label = match (self.midi.record_armed, self.midi.observer.armed()) {
                        (true, true) => "MIDI · REC · EOB",
                        (true, false) => "MIDI · REC",
                        (false, true) => "MIDI · EOB",
                        _ => "MIDI",
                    };
                    let midi_label = match self.midi.performance_status() {
                        Some(status) => format!("{midi_label} · {status}"),
                        None => midi_label.to_string(),
                    };
                    let midi_button = ui.menu_button(
                        if self.midi.record_armed {
                            egui::RichText::new(midi_label).color(ui_style::ACCENT_RED).strong()
                        } else {
                            egui::RichText::new(midi_label)
                        },
                        |ui| {
                            ui.set_max_width(420.0);
                            self.midi.activity_button(ui);
                            ui.strong("Input");
                            self.midi.draw(
                                ui,
                                &self.midi_output,
                                &mut self.instruments.performance_morph.midi_mappings,
                            );
                            ui.separator();
                            let transport_settled = self.midi_output_transport_settled();
                            self.midi_output.draw(ui, audio_ready, self.playing, self.midi.follow_clock, transport_settled, self.midi.led_port());
                        },
                    );
                    self.midi.activity_ui(ui, midi_button.response.rect, &self.midi_output);
                    midi_button.response.on_hover_text("Activity monitor · green left line for input, blue right line for output");
                    if self.midi.follow_clock != follow {
                        let follow = self.midi.follow_clock;
                        self.send_audio(AudioCommand::SetMidiClockFollow(follow));
                    }
                    self.midi.request_repaint(ctx);
                    if !cfg!(target_os = "android") && ui.available_size_before_wrap().x < 134.0 {
                        ui.end_row();
                    }
                    self.midi_output.draw_indicator(ui);
                    let (alabel, acolor) = if audio_ready {
                        ("Audio ready", ui_style::ACCENT_EMERALD)
                    } else {
                        ("Audio unavailable", ui.visuals().warn_fg_color)
                    };
                    ui.menu_button(egui::RichText::new(alabel).color(acolor), |ui| {
                        ui.set_max_width(360.0);
                        ui.label(&self.audio_status);
                        if audio_ready {
                            self.audio_render_health.show(ui);
                        }
                        if !audio_ready {
                            ui.separator();
                            ui.label("The transport display can run without an audio output.");
                        }
                    }).response.on_hover_text(&self.audio_status);
                    ui.separator();
                    let label = match self.sound_link.menu_label() {
                        "SoundLink" if self.rack_link.linked() => "SoundLink · Rack",
                        label => label,
                    };
                    ui.menu_button(label, |ui| {
                        self.sound_link.draw_controls(ui);
                        self.rack_link.draw_controls(ui);
                    });
                    if cfg!(target_os = "android") || (self.bytebus_lan.connected() && self.deck != Deck::Performance) {
                        self.bytebus_lan.button(ui);
                    }
                    if cfg!(target_os = "android") {
                        self.bytebus_studio.button(ui);
                    }
                    (file, ())
                }).inner
            })
            .inner;
        let _ = audio_status_open_unused;
        self.bytebus_lan.show_window(ctx);
        self.bytebus_studio.show_window(ctx);

        let modal_open = self.project_ui.dialog_open()
            || self.export_ui.dialog_open()
            || self.heavy_ui.dialog_open();

        let pattern_changed = self.cursor.moved_this_frame;
        self.cursor.moved_this_frame = false;
        let selected = self.selected_pattern;
        let previous_audible = self.lane_mix.audible_mask();
        let previous_channels = self.lane_mix.channels;
        let previous_buses = *self.lane_mix.mix_buses;
        let previous_dynamics = self.lane_mix.lane_dynamics;
        let editor_has_keys = !self.editor_input_blocked(ctx)
            && tracker_focus::owns_keyboard(ctx);
        if editor_has_keys {
            let scope = editing_history::scope(ctx);
            if (scope == editing_history::Scope::Patch && self.patch_studio_ui.layout == patch_studio_ui::PatchLayoutMode::Off)
                || (scope == editing_history::Scope::Song && self.deck != Deck::Song)
            {
                editing_history::set_scope(ctx, editing_history::Scope::Pattern);
            }
            self.deck.read_shortcuts(ctx);
            if self.patch_studio_ui.read_shortcut(ctx) {
                self.deck = Deck::Grid;
            }
            tracker_keys::apply_lane_mix_shortcuts(ctx, &mut self.lane_mix);
        }

        if editor_has_keys {
            match editing_history::scope(ctx) {
                editing_history::Scope::Patch => self.patch_studio_ui.read_history_shortcut(ctx),
                editing_history::Scope::Song => {
                    if let Some(action) = editing_history::Action::read(ctx) {
                        self.step_chain_history(action);
                    }
                }
                editing_history::Scope::Pattern => {}
            }
            if !self.handle_control_keys(ctx, selected) { match self.cursor.handle_input(
                ctx,
                &mut self.patterns[selected],
                &mut self.histories[selected],
            ) {
                PatternSync::None => {}
                PatternSync::Single(upd) => {
                    editing_history::set_scope(ctx, editing_history::Scope::Pattern);
                    self.send_audio(AudioCommand::SetCell {
                        pattern: selected,
                        lane: upd.lane,
                        row: upd.row,
                        cell: upd.cell,
                    });
                }
                PatternSync::NoteEntry(upd) => {
                    editing_history::set_scope(ctx, editing_history::Scope::Pattern);
                    self.send_audio(AudioCommand::SetCell {
                        pattern: selected,
                        lane: upd.lane,
                        row: upd.row,
                        cell: upd.cell,
                    });
                    self.preview_entered_note(upd.lane, upd.cell);
                }
                PatternSync::FullPattern => {
                    editing_history::set_scope(ctx, editing_history::Scope::Pattern);
                    self.push_full_pattern(selected);
                }
                PatternSync::Undo => self.step_history(selected, false),
                PatternSync::Redo => self.step_history(selected, true),
            } }
        }

        self.cursor.moved_this_frame |= pattern_changed;
        self.read_midi(ctx, modal_open);
        self.sync_midi_target();
        if self.visual_sampler.poll() {
            self.send_audio(AudioCommand::StopAudition);
        }
        let visual_drop = self.deck == Deck::Samples && self.show_waveform
            && !modal_open && self.visual_sampler.accepts_drop(ctx);
        let (hovering_wav, mut bank_actions) = if visual_drop {
            self.visual_sampler.use_drop(ctx);
            (false, Vec::new())
        } else {
            self.sampler_ui.poll_drag_and_drop(ctx)
        };
        self.viewport.sync_graph(&mut self.instruments.visual_graph);
        let hovering_wgsl = self.viewport.poll_shader_drop(ctx);
        self.viewport.poll_hot_reload(now);
        self.advance_offline_transport(now);

        self.sound_link.emit_frame(&self.latest_cv, self.playing);
        let (rack, presses) = self.rack_link.tick(ctx, self.offline_player.is_none());
        match rack {
            rack_link::Change::None => {}
            rack_link::Change::Install(shared) => self.send_audio(AudioCommand::SetRackLink(Some(shared))),
            rack_link::Change::Remove => self.send_audio(AudioCommand::SetRackLink(None)),
        }
        if presses.reset { self.perform(PerformanceSource::Manual, PerformanceAction::Reset); }
        if presses.play { self.perform(PerformanceSource::Manual, PerformanceAction::TogglePlay); }
        let local_word = (self.offline_player.is_none() && self.latest_cv.run_v > 2.5).then(|| {
            self.latest_cv.bytebus_v[..8].iter().enumerate().fold(0u8, |w,(i,v)|w|(u8::from(*v>5.0)<<i))
        });
        let remote_word = self.bytebus_lan.tick(ctx, local_word, self.lan_publications);
        let lan_now = std::time::Instant::now();
        if remote_word != self.lan_last || (remote_word.is_some() && self.lan_refreshed.is_none_or(|t|lan_now.duration_since(t)>=std::time::Duration::from_millis(100))) {
            self.lan_last = remote_word;
            self.lan_refreshed = Some(lan_now);
            self.send_audio(AudioCommand::SetLanWord(remote_word));
        }
        let mut visual_cv = self.latest_cv;
        if telemetry_generation == self.project_generation {
            for (gate, peak) in visual_cv.gate_v.iter_mut().zip(visual_gates) {
                *gate = gate.max(peak);
            }
        }
        let patch = &self.instruments.shader_bus;
        let probe = patch
            .route
            .lane
            .and(self.latest_shader.request)
            .map(|request| shader_bus::Probe {
                request,
                rotation: patch.rotation,
            });
        let eff_morph = if self.offline_player.is_some() {
            leviathan_dsp::control::resolve_morph_value(
                self.gesture.map_or(self.instruments.performance_morph.live_morph, |s| s.morph),
                &visual_cv.controls,
            )
        } else {
            self.effective_morph
        };
        let mut visual_bank = self.instruments.performance_morph.to_bank();
        if let Some(state) = self.gesture {
            [visual_bank.active_a, visual_bank.active_b] = state.pair;
        }
        self.viewport.set_visual_morph(
            &visual_bank,
            eff_morph,
        );
        if self.offline_player.is_some() {
            // Without an audio device the editor still previews the same score
            // and morph resolution. Live playback uses the worker's telemetry.
            self.effective_optical = leviathan_dsp::control::resolve_optical_params(
                self.instruments.optical_reader.to_dsp_params(),
                &visual_cv.controls,
                Some(&self.instruments.performance_morph.to_bank()),
                eff_morph,
            ).into();
        }
        self.viewport.set_audio_uniforms(
            leviathan_gpu::AudioUniforms::from_analysis(
                self.latest_analysis.level,
                self.latest_analysis.low,
                self.latest_analysis.mid,
                self.latest_analysis.high,
                self.latest_analysis.onset,
                self.instruments.audio_reactive,
            ),
        );
        if self.instruments.visual_mode == leviathan_core::control::RunMode::Free || self.offline_player.is_some() {
            self.viewport.set_optical_scan(self.effective_optical.scan_config());
        }
        self.viewport.scenes = self.instruments.scenes.curves();
        let preview = if cfg!(target_os = "android") && option_env!("LEVIATHAN_ANDROID_BACKEND") == Some("glow") {
            None
        } else {
            Some(if let Some(stream) = self.audio.visual_stream() {
                self.viewport.render_with_timeline(ctx, now, &visual_cv, &self.latest_scope, probe,
                    self.instruments.visual_mode, stream)
            } else {
                self.viewport.render_frame(ctx, now, &visual_cv, &self.latest_scope, probe)
            })
        };
        #[cfg(not(target_os="android"))]
        if let Some(id) = preview { self.viewport.present_projector(ctx, id); }
        if let Some(reply) = self.viewport.take_probe_result() {
            self.send_audio(AudioCommand::ShaderReply(reply));
        }
        if let Some(scan) = self.viewport.take_optical_scan() {
            self.audio.send_optical_frame(
                leviathan_dsp::optical_reader::OpticalWaveFrame {
                    left: scan.left,
                    right: scan.right,
                    energy: scan.energy,
                    contour_points: scan.contour_points,
                },
            );
        }

        let follow_row = self.follow_row(ctx, modal_open);
        let selected = self.selected_pattern;
        let arrangement = egui::TopBottomPanel::top("workspace_bar")
            .frame(ui_style::panel_frame())
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    self.menu_bar_ids[1] = Some(ui.id());
                    if cfg!(target_os = "android") {
                        self.deck.draw_tabs(ui);
                    } else {
                        self.deck.desktop_tabs(ui, &mut self.edit_lane_patch);
                    }
                    if let Some(status) = self.viewport.timeline_status() {
                        ui.colored_label(ui_style::ACCENT_AMBER, status);
                    }
                    ui.separator();
                    if self.patch_studio_ui.draw_toolbar_controls(ui) {
                        self.deck = Deck::Grid;
                    }
                    if cfg!(target_os = "android") {
                        ui.toggle_value(&mut self.viewport.studio.open, "Visual patch");
                        self.droid_memory_ui.button(ui, None);
                        self.draw_morph_strip(ui, eff_morph);
                    } else if self.deck == Deck::Scene {
                        ui.toggle_value(&mut self.viewport.studio.open, "Visual patch");
                        ui.toggle_value(&mut self.viewport.modeler.open, "Model studio");
                    } else if self.deck == Deck::Samples {
                        self.droid_memory_ui.button(ui, None);
                    }
                    self.control_lanes_ui
                        .draw_toolbar_button(ui, &self.patterns[selected]);
                    if cfg!(target_os = "android") {
                        ui.separator();
                    } else {
                        ui.end_row();
                    }
                    let arrangement = session_ui::draw_pattern_bar_inline(
                        ui,
                        &self.patterns,
                        self.selected_pattern,
                        self.playing,
                    );
                    ui.separator();
                    workflow_ui::transport_status(
                        ui, selected, self.latest_song, self.playing, self.transport_position,
                    );
                    // Keep the word, eight bits and optional held register together.
                    if ui.available_size_before_wrap().x < 260.0 {
                        ui.end_row();
                    } else {
                        ui.separator();
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        workflow_ui::bytebus_status(ui, &self.latest_cv, self.routed_byte)
                    });
                    #[cfg(target_os = "android")]
                    if let Some(orientation) = &self.android_orientation {
                        ui.separator();
                        ui.add_enabled_ui(!modal_open && self.android_files.as_ref().is_none_or(|f| !f.pending()),
                            |ui| orientation.draw(ui));
                    }
                    if self.capture_port.busy() {
                        ui.strong(self.rack_panel.busy_text(self.playing));
                        if let Some(slot) = self.capture_kit_slot {
                            ui.small(format!("Kit {}", slot + 1));
                        }
                    } else if !self.rack_panel.status.is_empty() {
                        ui.small(self.rack_panel.status);
                    }
                    if self.rework.busy() {
                        ui.small("REWORK processing");
                    }
                    arrangement
                }).inner
            })
            .inner;

        if let Some(action) = file.or_else(|| self.project_ui.show_dialog(ctx)) {
            self.apply_project_action(action);
        } else if !modal_open {
            if let Some(action) = arrangement {
                self.apply_arrangement_action(ctx, action);
            }
        }
        // Open can replace the entire bank, and arrangement actions can change
        // its selection. Render the remaining editors from that updated state.
        let selected = self.selected_pattern;
        if let Some(request) = self.export_ui.show_dialog(
            ctx,
            self.selected_pattern,
            !self.chain.as_slice().is_empty(),
            &self.instruments.shader_bus,
            self.instruments.optical_reader.enabled,
        ) {
            if let Err(error) = self.patch_studio_ui.plugins.capture() {
                self.export_ui.capture_error(error);
                return;
            }
            let snapshot = self.project_snapshot();
            #[cfg(not(target_os = "android"))]
            self.export_ui.start(ctx, snapshot, self.fill_active, request);
            #[cfg(target_os = "android")]
            self.export_ui.start_android(
                ctx, snapshot, self.fill_active, request,
                self.android_files.as_ref().and_then(android_files::Files::export_root),
            );
        }
        if let Some(request) = self.heavy_ui.show_dialog(
            ctx,
            self.selected_pattern,
            !self.chain.as_slice().is_empty(),
        ) {
            let snapshot = self.project_snapshot();
            self.heavy_ui.start(ctx, snapshot, self.fill_active, request);
        }
        #[cfg(not(target_os = "android"))]
        self.album_ui.draw(ctx, self.export_ui.last_wav());
        #[cfg(not(target_os = "android"))]
        match self.mastering_ui.draw(ctx, &mut self.instruments.mastering, self.project_ui.current_path()) {
            Some(mastering::Playback::Play(request)) => {
                self.send_audio(AudioCommand::Audition(request));
            }
            Some(mastering::Playback::Stop) => {
                self.send_audio(AudioCommand::StopAudition);
            }
            None => {}
        }

        if self.deck == Deck::Samples {
            egui::TopBottomPanel::top("sampler_views").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.selectable_label(self.show_waveform, "Waveform").on_hover_text("Trim a WAV and slice it into OtisKit").clicked() {
                        self.show_waveform = true;
                    }
                    if ui.selectable_label(!self.show_waveform && !self.show_kit, "Capture and Banks").on_hover_text("Load a WAV directly into a VarSampler bank or record a take").clicked() {
                        self.show_waveform = false;
                        self.show_kit = false;
                    }
                    if ui.selectable_label(!self.show_waveform && self.show_kit, "OtisKit").clicked() {
                        self.show_waveform = false;
                        self.show_kit = true;
                    }
                });
            });
        }
        let waveform_deck = self.deck == Deck::Samples && self.show_waveform;

        #[allow(unused_mut)]
        let mut touch_layout = cfg!(target_os = "android");
        #[cfg(test)]
        { touch_layout |= self.exercise_tablet_layout; }
        let screen = ctx.screen_rect();
        let portrait = touch_layout && screen.height() > screen.width();
        #[cfg(any(target_os = "android", test))]
        let landscape_rails = touch_layout && !portrait && !waveform_deck
            && ctx.available_rect().width() >= 940.0 && screen.height() >= 400.0;

        #[cfg(any(target_os = "android", test))]
        if landscape_rails {
            let rail_height = 48.0
                + egui::Frame::side_top_panel(&ctx.style()).inner_margin.sum().y;
            egui::TopBottomPanel::bottom("landscape_thumb_rails")
                .min_height(rail_height)
                .show(ctx, |ui| {
                    ui.add_enabled_ui(!modal_open, |ui| self.draw_landscape_rails(ui, selected));
                });
        }

        #[cfg(any(target_os = "android", test))]
        if portrait && !waveform_deck {
            // Reserve the octave row and both note rows on the first frame;
            // the bottom panel's one-row default would clip the keyboard until
            // a later sizing pass. Insets are already applied to the context.
            let style = ctx.style();
            let keyboard_height = 36.0 + 2.0 * 44.0
                + 2.0 * style.spacing.item_spacing.y
                + egui::Frame::side_top_panel(&style).inner_margin.sum().y;
            egui::TopBottomPanel::bottom("portrait_note_keys")
                .min_height(keyboard_height)
                .show(ctx, |ui| {
                    ui.add_enabled_ui(!modal_open, |ui| self.draw_touch_notes(ui, selected, true));
                });
        }

        if !modal_open {
            self.patch_studio_ui.set_custom_shader(self.viewport.custom_shader());
            self.patch_studio_ui.set_av_state(patch_studio_ui::AvPatchState {
                preview_tex: preview,
                shader_route: self.instruments.shader_bus.route,
                shader_rotation: self.instruments.shader_bus.rotation,
                shader_latched_word: self.latest_shader.latched.map(|r| r.word),
                chladni_shader_active: self.viewport.is_chladni_shader(),
                aquifer_shader_active: self.viewport.is_aquifer_swarm_shader(),
                scope: self.latest_scope,
            });
            let patch_bpm = self.midi.clock_bpm.filter(|_| self.midi.follow_clock)
                .map_or(self.bpm, |bpm| f64::from(bpm).clamp(40.0, 240.0));
            self.patch_studio_ui.tracker_lane = self.cursor.lane;
            let patch_actions = self.patch_studio_ui.show(
                ctx,
                self.playing,
                patch_bpm,
                &self.latest_patch_tel,
                &mut self.bytebus_studio,
            );
            if patch_actions.open_visual_studio { self.viewport.studio.open=true; }
            if patch_actions.open_scene_deck {
                self.deck = Deck::Scene;
            }
            if patch_actions.toggle_chladni_shader {
                self.viewport.toggle_chladni_shader();
            }
            if patch_actions.toggle_aquifer_shader {
                self.viewport.toggle_aquifer_swarm_shader();
            }
            if patch_actions.show_shield_scene {
                self.viewport.load_shield();
            }
            if let Some(shader) = patch_actions.custom_shader_update {
                self.viewport.restore_custom_shader(shader);
            }
            if let Some(route) = patch_actions.shader_route_update {
                if route.lane != self.instruments.shader_bus.route.lane {
                    self.latest_shader = shader_bus::Status::default();
                }
                self.instruments.shader_bus.route = route;
                self.send_audio(AudioCommand::SetShaderRoute(route));
            }
            if patch_actions.entered_right_window {
                self.deck = Deck::Grid;
            }
            if patch_actions.graph_changed {
                if let Err(error)=leviathan_dsp::patchbay::validate_runtime(&self.patch_studio_ui.graph) {
                    let reason = patch_studio_ui::describe_runtime_error(&self.patch_studio_ui.graph, &error);
                    self.patch_studio_ui.graph.enabled=false;
                    self.patch_studio_ui.status_msg=format!("Graph disabled: {reason}");
                }
            }
            if patch_actions.graph_changed || patch_actions.layout_changed {
                self.instruments.patch_studio = self.patch_studio_ui.snapshot();
            }
            if patch_actions.graph_changed {
                self.send_audio(AudioCommand::SetPatchGraph(Arc::new(self.patch_studio_ui.graph)));
            }
            if patch_actions.toggle_play {
                self.toggle_playing();
            }
            if patch_actions.play_from_cursor {
                self.play_from_cursor();
            }
            if patch_actions.reset_transport {
                self.perform(PerformanceSource::Manual, PerformanceAction::Reset);
            }
        }

        if self.morph_ui.open {
            let live_uniforms = leviathan_gpu::VisualUniforms::from_cv(&visual_cv, 0, 1, 1);
            let live = morph_ui::LiveMorphSnapshot {
                buses: self.lane_mix.mix_buses.settings().automation(),
                lane_patches: &self.lane_patches,
                cz: &self.instruments.cz,
                lane_channels: self.lane_mix.dsp_channels(),
                lane_inserts: &self.instruments.lane_inserts,
                mixer_eq: self.instruments.mixer_eq,
                mixer_drive: self.instruments.mixer_drive,
                master_send: self.master_send,
                space_level: self.instruments.echo.space_level,
                bender_params: self.bender_params,
                optical: self.instruments.optical_reader,
                shader_return_centre: self.instruments.shader_bus.keying().centre_norm(),
                visual: live_uniforms,
            };
            let morph_actions = self.morph_ui.draw_editor_window(
                ctx,
                &mut self.instruments.performance_morph,
                eff_morph,
                &live,
            );
            if morph_actions.bank_changed {
                self.send_audio(AudioCommand::SetMorphBank(Arc::new(
                    self.instruments.performance_morph.to_bank(),
                )));
            }
            self.publish_morph(&morph_actions);
            if morph_actions.midi_cc_changed {
                self.send_audio(AudioCommand::SetMorphMidiCc(
                    self.instruments.performance_morph.midi_cc,
                ));
            }
        }

        {
            let sel_pat = self.selected_pattern;
            if !modal_open {
                self.viewport.model_window(ctx);
            }
            if !modal_open && self.viewport.studio_window(ctx, preview, &mut self.instruments.visual_graph,
                &mut self.patterns[sel_pat], &mut self.histories[sel_pat], self.cursor.row, &mut self.morph_ui) {
                editing_history::set_scope(ctx,editing_history::Scope::Pattern);
                self.push_full_pattern(sel_pat);
            }
            let from = self.pattern_start_beat(sel_pat);
            let notes = self.viewport.write_colony_notes(&mut self.patterns[sel_pat], &mut self.histories[sel_pat], from);
            let bytes = self.viewport.write_pond_bytes(&mut self.patterns[sel_pat], &mut self.histories[sel_pat], from);
            let chain = if self.chain.as_slice().is_empty() { vec![sel_pat] } else { self.chain.as_slice().iter().map(|&p| usize::from(p)).collect() };
            if let Some(message) = self.viewport.hear_pond(chain.iter().filter_map(|&p| self.patterns.get(p))) {
                self.cursor.last_edit_msg = message;
            }
            if let Some(message) = notes.or(bytes) {
                editing_history::set_scope(ctx, editing_history::Scope::Pattern);
                self.cursor.last_edit_msg = message;
                self.push_full_pattern(sel_pat);
            }
            if self.control_lanes_ui.draw_window(
                ctx,
                sel_pat,
                &mut self.patterns[sel_pat],
                &mut self.histories[sel_pat],
                &self.lane_patches,
            ) {
                self.push_full_pattern(sel_pat);
            }
        }

        let mut song_action = None;
        if self.deck != Deck::Grid && !waveform_deck {
            let workspace = ctx.available_rect();
            let drawer = !touch_layout
                && (self.patch_studio_ui.layout == patch_studio_ui::PatchLayoutMode::RightSplit
                    || workspace.width() < 950.0);
            let mixer_deck = self.deck == Deck::Mixer;
            let song_drawer = drawer && self.deck == Deck::Song;
            let draw_deck = |ui: &mut egui::Ui| {
                if self.deck != Deck::Song {
                    editing_history::mark_interaction(ui, editing_history::Scope::Pattern);
                }
                let scroll = if portrait || drawer {
                    egui::ScrollArea::both()
                } else {
                    egui::ScrollArea::vertical()
                };
                scroll
                    .id_salt((self.deck, self.deck == Deck::Voice && self.edit_lane_patch))
                    .show(ui, |ui| match self.deck {
                        Deck::Grid => {}
                        Deck::Performance => self.draw_performance(ui, eff_morph, preview),
                        Deck::Output => {
                            #[cfg(not(target_os = "android"))]
                            self.draw_output(ui);
                        }
                        Deck::Voice => self.draw_voice_deck(ui),
                        Deck::Mixer => self.draw_mixer_deck(ui),
                        Deck::Routing => self.draw_routing_deck(ui),
                        Deck::Samples => {
                            bank_actions.extend(self.draw_samples_deck(ui, hovering_wav))
                        }
                        Deck::Scene => {
                            self.draw_visual_run_mode(ui);
                            if let Some(preview) = preview {
                                self.draw_scene_deck(ui, preview, hovering_wgsl);
                            } else {
                                ui.label("Shader feedback is disabled in the Glow recovery build.");
                            }
                        }
                        Deck::Song => {
                            song_action = session_ui::draw_song(
                                ui,
                                &self.patterns,
                                selected,
                                &self.chain,
                                self.latest_song,
                                self.playing,
                                self.chain_editable(),
                                &self.chain_history,
                                &self.chain_status,
                                &mut self.instruments.scenes,
                                self.bpm, self.latest_cv.scene_phase,
                                &mut self.timeline,
                                scenes::timeline::Sources {
                                    patches: &self.lane_patches,
                                    graph: &self.patch_studio_ui.graph,
                                    gestures: &self.instruments.gestures,
                                },
                            );
                        }
                    });
            };
            if portrait {
                // Touch keys and safe-area insets have already reserved their
                // space. Keep the tracker header and rows visible above this deck.
                let max_height = (ctx.available_rect().height() - 260.0).max(80.0);
                let height = (screen.height() * 0.24).clamp(100.0, 270.0).min(max_height);
                egui::TopBottomPanel::bottom("portrait_workflow_deck")
                    .exact_height(height)
                    .show(ctx, draw_deck);
            } else if song_drawer {
                // Leave enough room for the score and the selected process together.
                let max = (workspace.height() - 245.).max(100.);
                egui::TopBottomPanel::bottom("song_timeline_drawer")
                    .resizable(true)
                    .default_height(635_f32.min(max))
                    .height_range(100.0..=max)
                    .show(ctx, draw_deck);
            } else if drawer {
                // The patch panel already owns the right side. Keep context
                // controls below the tracker instead of reserving a third column.
                let max_height = (workspace.height() - 170.0).max(100.0);
                let height = (workspace.height() * 0.34).clamp(140.0, 250.0).min(max_height);
                egui::TopBottomPanel::bottom("tracker_context_drawer")
                    .resizable(true)
                    .default_height(height)
                    .height_range(100.0..=max_height)
                    .show(ctx, draw_deck);
            } else {
                let width = if screen.width() >= 1200.0 && mixer_deck {
                    (screen.width() * 0.44).clamp(520.0, 600.0)
                } else if screen.width() >= 1200.0 {
                    (screen.width() * 0.40).clamp(440.0, 560.0)
                } else {
                    (screen.width() * 0.35).clamp(320.0, 420.0)
                };
                egui::SidePanel::right(if mixer_deck { "mixer_deck" } else { "workflow_deck" })
                    .resizable(true)
                    .default_width(width)
                    .width_range(320.0..=640.0)
                    .show(ctx, draw_deck);
            }
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            self.inspector_drag_recorded = false;
        }

        for action in bank_actions {
            let cmd = match action {
                BankAction::Extended(sampler) => AudioCommand::SetExtendedSampler(sampler),
                BankAction::SetWindow(mode) => AudioCommand::SetSamplerWindow(mode),
                BankAction::Load {
                    bank,
                    samples,
                    c4_rate_hz,
                } => AudioCommand::LoadSampleBank {
                    bank,
                    samples,
                    c4_rate_hz,
                },
                BankAction::ResetRom { bank } => AudioCommand::ResetSampleBank { bank },
                BankAction::SetRegion { bank, region } => {
                    AudioCommand::SetSampleRegion { bank, region }
                }
            };
            self.send_audio(cmd);
        }

        let tracker = egui::CentralPanel::default().show(ctx, |ui| {
            editing_history::mark_interaction(ui, editing_history::Scope::Pattern);
            if waveform_deck {
                egui::ScrollArea::vertical().id_salt("waveform_deck").show(ui, |ui| {
                    ui.add_enabled_ui(!modal_open, |ui| self.draw_visual_sampler(ui));
                });
                return None;
            }
            #[cfg(any(target_os = "android", test))]
            if touch_layout {
                if !modal_open {
                    self.draw_tablet_scrub(ui, selected);
                    if !portrait && !landscape_rails {
                        self.draw_touch_notes(ui, selected, false);
                    }
                } else {
                    self.tablet_scrub.end_drag();
                }
            }
            let pattern_length = self.patterns[selected].length;
            let has_chain = !self.chain.as_slice().is_empty();
            let audio_selection = self.control_editor.selection.is_none();
            let (generate, midi_file) = ui
                .horizontal_wrapped(|ui| {
                    self.menu_bar_ids[2] = Some(ui.id());
                    let undo_n = self.histories[selected].undo_len();
                    let redo_n = self.histories[selected].redo_len();
                    let undo_label = if portrait { format!("Undo ({undo_n})") }
                        else { format!("Undo pattern ({undo_n})") };
                    let redo_label = if portrait { format!("Redo ({redo_n})") }
                        else { format!("Redo pattern ({redo_n})") };
                    if ui
                        .add_enabled(undo_n > 0, egui::Button::new(undo_label))
                        .on_hover_text("Undo pattern · Ctrl+Z / Cmd+Z")
                        .clicked()
                    {
                        editing_history::set_scope(ui.ctx(), editing_history::Scope::Pattern);
                        self.step_history(selected, false);
                    }
                    if ui
                        .add_enabled(redo_n > 0, egui::Button::new(redo_label))
                        .on_hover_text("Redo pattern · Ctrl+Y / Ctrl+Shift+Z")
                        .clicked()
                    {
                        editing_history::set_scope(ui.ctx(), editing_history::Scope::Pattern);
                        self.step_history(selected, true);
                    }
                    ui.separator();
                    if ui.add_enabled(audio_selection, egui::Button::new("Copy")).on_hover_text("Copy audio notes · Ctrl+C")
                        .on_disabled_hover_text("Use Copy controls below, or select an audio lane.").clicked() {
                        if let Some(text) = self.cursor.copy_selection(&self.patterns[selected]) {
                            ui.ctx().copy_text(text);
                        }
                    }
                    if ui.add_enabled(audio_selection, egui::Button::new("Cut")).on_hover_text("Cut audio notes · Ctrl+X")
                        .on_disabled_hover_text("Use Cut controls below, or select an audio lane.").clicked() {
                        if let Some(text) = self.cursor.cut_selection(
                            &mut self.patterns[selected],
                            &mut self.histories[selected],
                        ) {
                            ui.ctx().copy_text(text);
                            self.push_full_pattern(selected);
                        }
                    }
                    if ui
                        .add_enabled(audio_selection && self.cursor.clipboard.is_some(), egui::Button::new("Paste"))
                        .on_hover_text("Ctrl+V")
                        .clicked()
                        && self.cursor.paste_selection(
                            &mut self.patterns[selected],
                            &mut self.histories[selected],
                        )
                    {
                        self.push_full_pattern(selected);
                    }
                    ui.separator();
                    for (label, semi, tip) in [
                        ("-12", -12, "Ctrl+Shift+Down (-1 octave)"),
                        ("-1", -1, "Ctrl+Down (-1 semitone)"),
                        ("+1", 1, "Ctrl+Up (+1 semitone)"),
                        ("+12", 12, "Ctrl+Shift+Up (+1 octave)"),
                    ] {
                        if ui.add_enabled(audio_selection, egui::Button::new(label)).on_hover_text(tip)
                            .on_disabled_hover_text("Select an audio lane to transpose notes.").clicked() {
                            self.cursor.transpose_selection(
                                &mut self.patterns[selected],
                                &mut self.histories[selected],
                                semi,
                            );
                            self.push_full_pattern(selected);
                        }
                    }
                    ui.separator();
                    let (gen_act, midi_act) = ui
                        .add_enabled_ui(!modal_open, |ui| {
                            (
                                ui.add_enabled_ui(audio_selection, |ui| self.gen_ui
                                    .pattern_tools(ui, &mut self.cursor, pattern_length)).inner,
                                self.gen_ui.midi_files(ui, has_chain),
                            )
                        })
                        .inner;
                    ui.separator();
                    ui.checkbox(&mut self.follow_playback, "Follow")
                        .on_hover_text("Follow playback: show the playing pattern and keep its row visible.");
                    if !touch_layout {
                        ui.checkbox(&mut self.preview_edits, "Preview edits")
                            .on_hover_text("Audition each entered note while paused. Playback, deletes, velocity edits and pasted blocks do not audition.");
                        if ui.add_enabled(!modal_open && audio_selection && self.can_audition_step(), egui::Button::new("Audition step"))
                            .on_hover_text("Hear the selected active note while paused without changing it or moving the cursor.")
                            .clicked()
                        {
                            self.audition_selected_step();
                        }
                    }
                    ui.label(
                        egui::RichText::new(format!("Oct {} · Step {}", self.cursor.base_octave, self.cursor.edit_step))
                            .monospace()
                            .color(ui_style::ACCENT_CYAN),
                    )
                    .on_hover_text("Change octave with - or =, and edit step with [ or ]");
                    ui.separator();
                    let (bw, bh) = self.cursor.active_rect().dimensions();
                    ui.label(
                        egui::RichText::new(format!("{bw}×{bh} · {}", self.cursor.last_edit_msg))
                            .monospace()
                            .color(ui_style::TEXT_MUTED),
                    )
                    .on_hover_text(self.cursor.column.label());
                    (gen_act, midi_act)
                })
                .inner;
            if let Some(action) = generate {
                if self.cursor.generate(
                    &mut self.patterns[selected],
                    &mut self.histories[selected],
                    action,
                ) {
                    self.push_full_pattern(selected);
                }
            }
            ui.separator();

            self.draw_tracker_grid(ui, selected, portrait, follow_row);
            midi_file
        });
        if let Some(action) = tracker.inner {
            self.apply_midi_file(action);
            ctx.request_repaint();
        }

        if !modal_open {
            if let Some(action) = song_action {
                self.apply_arrangement_action(ctx, action);
                ctx.request_repaint();
            }
        }

        if !modal_open {
            let actions = self.droid_memory_ui.draw(ctx, &mut self.instruments.droid_memory, &self.droid_memory_seconds);
            if actions.changed {
                self.send_audio(AudioCommand::SetDroidMemory(self.instruments.droid_memory.runtime()));
            }
            if let Some(bank) = actions.clear { self.send_audio(AudioCommand::ClearDroidMemory(bank)); }
        }
        if !modal_open && self.splice_ui.draw(ctx, &mut self.instruments.splice) {
            self.send_audio(AudioCommand::SetSplice(self.instruments.splice));
        }
        #[cfg(target_os = "linux")]
        if self.muse_canvas.tick(ctx,&mut self.instruments.perc.muse,self.muse_lights){
            self.send_audio(AudioCommand::SetPerc(self.instruments.perc));
        }
        #[cfg(target_os = "linux")]
        if self.fpga_canvas.tick(ctx, &mut self.instruments.perc) {
            self.send_audio(AudioCommand::SetPerc(self.instruments.perc));
        }
        #[cfg(target_os = "linux")]
        if self.scan_canvas.tick(ctx, &mut self.instruments.perc) {
            self.send_audio(AudioCommand::SetPerc(self.instruments.perc));
        }
        if !modal_open && self.perc_ui.draw(ctx, &mut self.instruments.perc) {
            self.send_audio(AudioCommand::SetPerc(self.instruments.perc));
        }
        if !modal_open && self.jungle_ui.draw(ctx, &mut self.instruments.jungle) {
            self.send_audio(AudioCommand::SetJungle(self.instruments.jungle));
        }
        if !modal_open && self.esq1_ui.draw(ctx, &mut self.instruments.esq1) {
            self.send_audio(AudioCommand::SetEsq1(self.instruments.esq1));
        }
        if !modal_open {
            let edits = self.ion_ui.draw(ctx, &mut self.instruments.ion);
            if let Some(lane) = edits.program {
                self.send_audio(AudioCommand::SetIonProgram { lane, program: self.instruments.ion.program(lane) });
            }
            if let Some(lane) = edits.wheels {
                self.send_audio(AudioCommand::SetIonWheels { lane, wheels: self.instruments.ion.wheels(lane) });
            }
        }
        if !modal_open && self.opm_ui.draw(ctx, &mut self.instruments.opm) {
            self.send_audio(AudioCommand::SetOpm(self.instruments.opm));
        }
        if !modal_open && self.cz_ui.draw(ctx, &mut self.instruments.cz) {
            self.send_audio(AudioCommand::SetCz(self.instruments.cz));
        }
        if previous_buses != *self.lane_mix.mix_buses {
            self.send_audio(AudioCommand::SetMixBuses(self.lane_mix.mix_buses.settings()));
        }
        let audible = self.lane_mix.audible_mask();
        if audible != previous_audible {
            self.send_audio(AudioCommand::SetLaneAudibleMask(audible));
        }
        if self.lane_mix.channels != previous_channels {
            self.send_audio(AudioCommand::SetLaneChannels(self.lane_mix.dsp_channels()));
        }
        for (lane, (new, old)) in self.lane_mix.lane_dynamics.into_iter().zip(previous_dynamics).enumerate() {
            if new != old {
                self.send_audio(AudioCommand::SetLaneDynamics { lane, settings: new.0 });
            }
        }
        self.sync_midi_target();
        let mut lights = self.feedback();
        lights.morph = eff_morph;
        if let Some(state) = self.gesture {
            [lights.a, lights.b] = state.pair;
            lights.muted |= state.muted;
            lights.fill |= state.fill;
        }
        self.midi.update_pad_lights(lights, (now * 4.0) as u64 % 2 == 0);
        self.histories[self.selected_pattern].end_control_frame(ctx);
        if !ctx.input(|i| i.pointer.any_down()) {
            self.chain_history.finish();
        }
        if self.audio.has_pending() {
            ctx.request_repaint();
        }
        if self.playing
            || self.applied_play_request != self.play_request
            || self.capture_port.busy()
            || self.bus_meters.iter().any(|m| m.is_active(now))
            || self.master_meters.is_active(now)
        {
            if cfg!(target_os = "android") && option_env!("LEVIATHAN_ANDROID_BACKEND") == Some("glow") {
                ctx.request_repaint_after(std::time::Duration::from_millis(33));
            } else {
                self.viewport.request_next_frame(ctx, now);
            }
        }
    }
}

#[cfg(not(target_os = "android"))]
const CLI_USAGE: &str = "\
Usage:
  leviathan-app
  leviathan-app --catalog [--compact | --pretty] [--section <machines|params|controls|fx|morph|optical|enums|limits|quirks|patch>]
  leviathan-app --validate <project.leviathan.json> [--json]
  leviathan-app --inspect <project.leviathan.json> [--pretty | --summary]
  leviathan-app --render-release <project.leviathan.json> <folder> [--chain] [--loops <n>] [--tail <sec>] [--end-fade <sec>] [--rate <hz>] [--stems]
  leviathan-app --render-av <project.leviathan.json> <new.mp4> [--chain] [--loops <n>] [--tail <sec>] [--end-fade <sec>] [--rate <hz>]
  leviathan-app --render-wav <project.leviathan.json> <out.wav|out_dir> [--chain] [--loops <n>] [--tail <sec>] [--end-fade <sec>] [--rate <hz>] [--float32|--pcm24|--pcm16] [--stems] [--stats-json <path>] [--probe OUT.json] [--probe-window bar|beat|pattern|seconds:N]
  leviathan-app --master IN.wav --master-spec SPEC.json --render-wav OUT.wav [--rate <hz>] [--float32|--pcm24|--pcm16] [--stats-json PATH] [--match-loudness]
  leviathan-app --probe OUT.json <project.leviathan.json> [--chain] [--loops <n>] [--tail <sec>] [--rate <hz>] [--probe-window bar|beat|pattern|seconds:N]
  leviathan-app --export-heavy <project.leviathan.json | --starter> <out_dir> [options]

Options:
  --chain               Export the project's song chain instead of a single pattern
  --end-fade <sec>      Fade the end of WAV audio, within its existing length (0 = off)
  --rate <hz>           Output WAV sample rate in Hz (default: 48000)
  --float32 / --pcm24 / --pcm16   Output WAV encoding (default: pcm16; float32 for MERT/LUFS analysis)
  --stems               Export lane, FX/AUX and master WAVs with a stems.json manifest
  --probe OUT.json      Measure mix taps and Patch Studio Probe nodes
  --probe-window        Analysis window (default: bar)
  --stats-json <path>   Write WAV render stats JSON (loudness and stage stats in mastering mode)
  --match-loudness      Also write OUT.matched.wav for loudness-matched listening
  --pattern <index>     Select pattern index (decimal or 0x hex) for pattern export
  --name <score_name>   Score identifier (default: derived from output folder or project)
  --compile-c           Invoke hvcc (-g c) to emit C/C++ sources under <out_dir>/heavy/c
  --hvcc <path>         Explicit path to the hvcc executable (implies --compile-c)
  --fill                Evaluate baseline transport with FILL active
  -h, --help            Print this usage summary";

#[cfg(not(target_os = "android"))]
pub fn run_cli_main<I: IntoIterator<Item = String>>(args: I) -> cli_parity::CliOutcome {
    let args: Vec<String> = args.into_iter().collect();
    if args.is_empty() {
        return cli_parity::CliOutcome::LaunchGui;
    }
    if args[0] == "--validate" {
        return run_validate_cli(&args[1..]);
    }
    match try_run_cli(args) {
        Ok(true) => cli_parity::CliOutcome::Exit(0),
        Ok(false) => cli_parity::CliOutcome::LaunchGui,
        Err(message) => {
            eprintln!("leviathan-app: {message}");
            cli_parity::CliOutcome::Exit(2)
        }
    }
}

#[cfg(not(target_os = "android"))]
fn cli_argument(args: &[String], position: usize) -> Option<&str> {
    args.get(position).map(String::as_str)
        .filter(|arg| !arg.is_empty() && !arg.starts_with("--") && *arg != "-h")
}

#[cfg(not(target_os = "android"))]
fn cli_folder(flag: &str, path: &std::path::Path) -> Result<(), String> {
    let wav_name = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("wav"));
    if path.is_file() || (wav_name && !path.is_dir()) {
        return Err(format!("{flag} needs an output folder, got {}", path.display()));
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn cli_file(flag: &str, kind: &str, path: &std::path::Path) -> Result<(), String> {
    if path.is_dir() {
        return Err(format!("{flag} needs {kind}, got folder {}", path.display()));
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn run_validate_cli(rest: &[String]) -> cli_parity::CliOutcome {
    let Some(path) = cli_argument(rest, 0).map(std::path::Path::new) else {
        eprintln!("leviathan-app: --validate requires a project file");
        return cli_parity::CliOutcome::Exit(2);
    };
    if let Err(error) = cli_file("--validate", "a project file", path) {
        eprintln!("leviathan-app: {error}");
        return cli_parity::CliOutcome::Exit(2);
    }
    let mut as_json = false;
    for flag in &rest[1..] {
        match flag.as_str() {
            "--json" => as_json = true,
            other => {
                eprintln!("leviathan-app: Unknown --validate flag {other:?}");
                return cli_parity::CliOutcome::Exit(2);
            }
        }
    }
    match cli_parity::validate_project_file(path) {
        Ok(report) => {
            if as_json {
                println!("{}", serde_json::to_string(&report).unwrap_or_default());
            } else {
                for info in &report.infos {
                    println!("INFO {}: {}", info.path, info.message);
                }
                for error in &report.errors {
                    println!("ERROR {}: {}", error.path, error.message);
                }
                for w in &report.warnings {
                    println!("WARN {}: {}", w.path, w.message);
                }
                if report.ok {
                    println!("OK ({} warnings)", report.warnings.len());
                }
            }
            cli_parity::CliOutcome::Exit(if report.ok { 0 } else { 1 })
        }
        Err(err) => {
            eprintln!("leviathan-app: {err}");
            cli_parity::CliOutcome::Exit(2)
        }
    }
}

#[cfg(not(target_os = "android"))]
pub fn try_run_cli<I: IntoIterator<Item = String>>(args: I) -> Result<bool, String> {
    let args: Vec<String> = args.into_iter().collect();
    if args.is_empty() {
        return Ok(false);
    }
    if args.len() == 1 && matches!(args[0].as_str(), "-h" | "--help") {
        println!("{CLI_USAGE}");
        return Ok(true);
    }
    // Not in the usage text: the plugin scanner starts this for each file.
    if args[0] == plugin_ui::SCAN_FLAG {
        let path = args.get(1).ok_or("no plugin file given")?;
        return leviathan_plugins::child_scan(std::path::Path::new(path)).map(|()| true);
    }
    if args[0] == "--catalog" {
        let mut pretty = false;
        let mut section: Option<&str> = None;
        let mut idx = 1;
        while idx < args.len() {
            match args[idx].as_str() {
                "--compact" => { pretty = false; idx += 1; }
                "--pretty" => { pretty = true; idx += 1; }
                "--section" => {
                    let val = cli_argument(&args, idx + 1).ok_or("--section requires a section name")?;
                    section = Some(val);
                    idx += 2;
                }
                other => return Err(format!("Unknown --catalog flag {other:?}")),
            }
        }
        let catalog = cli_parity::build_catalog(section)?;
        let text = if pretty {
            serde_json::to_string_pretty(&catalog)
        } else {
            serde_json::to_string(&catalog)
        }
        .map_err(|e| e.to_string())?;
        println!("{text}");
        return Ok(true);
    }
    if args[0] == "--inspect" {
        let path = std::path::Path::new(cli_argument(&args, 1).ok_or("--inspect requires a project file")?);
        cli_file("--inspect", "a project file", path)?;
        let mut pretty = false;
        let mut summary = false;
        for flag in &args[2..] {
            match flag.as_str() {
                "--pretty" => pretty = true,
                "--summary" => summary = true,
                other => return Err(format!("Unknown --inspect flag {other:?}")),
            }
        }
        let proj = project::load(path)?;
        let inspected = cli_parity::inspect_project(&proj);
        if summary {
            print!("{}", cli_parity::format_inspect_summary(&inspected));
        } else {
            let text = if pretty {
                serde_json::to_string_pretty(&inspected)
            } else {
                serde_json::to_string(&inspected)
            }
            .map_err(|e| e.to_string())?;
            println!("{text}");
        }
        return Ok(true);
    }
    if args[0] == "--validate" {
        match run_validate_cli(&args[1..]) {
            cli_parity::CliOutcome::Exit(0) => return Ok(true),
            cli_parity::CliOutcome::Exit(_) => return Err("Project validation failed".into()),
            cli_parity::CliOutcome::LaunchGui => return Ok(false),
        }
    }
    if args[0] == "--master" {
        mastering::run_cli(&args)?;
        return Ok(true);
    }
    if matches!(args[0].as_str(), "--render-wav" | "--render-av" | "--render-release" | "--probe") {
        let release = args[0] == "--render-release";
        let movie = args[0] == "--render-av" || release;
        if movie && args.iter().skip(1).any(|s| (s == "--stems" && !release) || matches!(s.as_str(), "--probe" | "--probe-window" | "--stats-json") || cli_parity::parse_render_wav_encoding(s).is_some()) {
            return Err(format!("{} supports --chain, --loops, --tail, --end-fade and --rate{}", args[0], if release { " plus --stems" } else { "" }));
        }
        let probe_only = args[0] == "--probe";
        let leading_stems = !probe_only && args.get(2).is_some_and(|arg| arg == "--stems");
        let last_position = if leading_stems { 3 } else { 2 };
        let (project_arg, wav, mut probe_path) = if probe_only {
            let output = cli_argument(&args, 1).ok_or("--probe requires a JSON output path")?;
            let project = cli_argument(&args, 2).ok_or("--probe requires a project file")?;
            (project, None, Some(std::path::PathBuf::from(output)))
        } else {
            let project = cli_argument(&args, 1).ok_or_else(|| format!("{} requires a project file",args[0]))?;
            let destination = cli_argument(&args, last_position).ok_or(if leading_stems {
                "--stems needs an output folder"
            } else if release {
                "--render-release requires an output folder"
            } else if movie {
                "--render-av requires an output path"
            } else {
                "--render-wav requires an output path"
            })?;
            (project, Some(std::path::PathBuf::from(destination)), None)
        };
        let proj_path = std::path::Path::new(project_arg);
        let mut probe_window = None;
        let mut settings = export::ExportSettings { stems: leading_stems, ..Default::default() };
        let mut stats_json: Option<std::path::PathBuf> = None;
        let mut idx = last_position + 1;
        while idx < args.len() {
            match args[idx].as_str() {
                "--chain" => {
                    settings.source = export::ExportSource::Chain;
                    idx += 1;
                }
                "--stems" => {
                    settings.stems = true;
                    idx += 1;
                }
                "--loops" => {
                    let val = cli_argument(&args, idx + 1).ok_or("--loops requires a number")?;
                    settings.loops = val.parse::<u32>().map_err(|_| format!("Invalid --loops {val:?}"))?;
                    idx += 2;
                }
                "--tail" => {
                    let val = cli_argument(&args, idx + 1).ok_or("--tail requires seconds")?;
                    settings.tail_seconds = val.parse::<f64>().map_err(|_| format!("Invalid --tail {val:?}"))?;
                    idx += 2;
                }
                "--end-fade" => {
                    let val = cli_argument(&args, idx + 1).ok_or("--end-fade requires seconds")?;
                    settings.end_fade_seconds = val.parse::<f64>().map_err(|_| format!("Invalid --end-fade {val:?}"))?;
                    idx += 2;
                }
                "--rate" => {
                    let val = cli_argument(&args, idx + 1).ok_or("--rate requires Hz")?;
                    settings.sample_rate = val.parse::<u32>().map_err(|_| format!("Invalid --rate {val:?}"))?;
                    idx += 2;
                }
                "--probe" if !probe_only && probe_path.is_none() => {
                    let path = cli_argument(&args, idx + 1).ok_or("--probe requires a JSON output path")?;
                    probe_path = Some(std::path::PathBuf::from(path));
                    idx += 2;
                }
                "--probe-window" => {
                    let value = cli_argument(&args, idx + 1).ok_or("--probe-window requires a resolution")?;
                    probe_window = Some(value.parse::<probes::ProbeWindow>()?);
                    idx += 2;
                }
                "--stats-json" => {
                    let val = cli_argument(&args, idx + 1).ok_or("--stats-json requires a file path")?;
                    stats_json = Some(std::path::PathBuf::from(val));
                    idx += 2;
                }
                flag if cli_parity::parse_render_wav_encoding(flag).is_some() => {
                    settings.encoding = cli_parity::parse_render_wav_encoding(flag).unwrap();
                    idx += 1;
                }
                other => return Err(format!("Unknown {} flag {other:?}", args[0])),
            }
        }
        if probe_only && (settings.stems || stats_json.is_some()) {
            return Err("--stems and --stats-json require --render-wav".into());
        }
        if probe_window.is_some() && probe_path.is_none() {
            return Err("--probe-window requires --probe".into());
        }
        if let Some(out) = &wav {
            if release {
                cli_folder("--render-release", out)?;
            } else if movie {
                cli_file("--render-av", "an MP4 output file", out)?;
            } else if settings.stems {
                cli_folder("--stems", out)?;
            } else {
                cli_file("--render-wav", "a WAV output file", out)?;
            }
        }
        if let Some(out) = &probe_path {
            cli_file("--probe", "a JSON output file", out)?;
        }
        if let Some(out) = &stats_json {
            cli_file("--stats-json", "a JSON output file", out)?;
        }
        cli_file(&args[0], "a project file", proj_path)?;
        let proj = project::load(proj_path)?;
        if let Some(clips) = &proj.instruments.clip_lanes {
            for (_, warning) in clips.tempo_warnings(proj.bpm) {
                eprintln!("Warning: {warning}");
            }
        }
        if movie {
            let destination = wav.expect("render-av output");
            let launch = if release { export::ExportJob::release } else { export::ExportJob::movie };
            let job = launch(proj, false, export::ExportRequest {settings, destination})
                .map_err(|e| format!("A/V export setup failed: {e}"))?;
            let written = job.finish().map_err(|e| format!("A/V export failed: {e}"))?;
            println!("Wrote {}: {}", if release { "release" } else { "movie" }, written.display());
            return Ok(true);
        }
        if let Some(path) = probe_path {
            fn absolute_output(path: &std::path::Path) -> std::path::PathBuf {
                path.canonicalize().unwrap_or_else(|_| {
                    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
                    parent.canonicalize().unwrap_or_else(|_| parent.to_path_buf())
                        .join(path.file_name().unwrap_or_default())
                })
            }
            let normalized = absolute_output(&path);
            if normalized == absolute_output(proj_path)
                || stats_json.as_deref().is_some_and(|stats| normalized == absolute_output(stats))
                || wav.as_deref().is_some_and(|out| normalized == absolute_output(out))
            {
                return Err("--probe needs a separate output path".into());
            }
            if settings.stems && wav.as_deref().is_some_and(|out| normalized.starts_with(absolute_output(out))) {
                return Err("--probe output must be outside the stems directory".into());
            }
            export::render_with_probes(proj, settings, wav.clone(), probes::ProbeRequest {
                path: path.clone(), window: probe_window.unwrap_or_default(),
            }).map_err(|e| format!("Probe render failed: {e}"))?;
            println!("Wrote probes: {}", path.display());
        } else if let Some(destination) = &wav {
            let job = export::ExportJob::start(proj, false, export::ExportRequest {
                settings, destination: destination.clone(),
            }).map_err(|e| format!("WAV export setup failed: {e}"))?;
            job.finish().map_err(|e| format!("WAV export failed: {e}"))?;
        }
        let Some(written) = wav else { return Ok(true); };
        if let Some(stats_path) = stats_json {
            let master_wav = if settings.stems {
                written.join("master.wav")
            } else {
                written.clone()
            };
            let stats = cli_parity::compute_wav_stats(&master_wav)?;
            let body = serde_json::to_string_pretty(&stats).map_err(|e| e.to_string())?;
            std::fs::write(&stats_path, format!("{body}\n"))
                .map_err(|e| format!("Failed to write stats JSON {}: {e}", stats_path.display()))?;
        }
        println!("Rendered WAV: {}", written.display());
        return Ok(true);
    }
    if args[0] == "--stems" {
        if let Some(path) = cli_argument(&args, 1) {
            cli_folder("--stems", std::path::Path::new(path))?;
        }
        return Err("--stems requires --render-wav".into());
    }
    if args[0] != "--export-heavy" {
        return Err(format!("Unknown argument {:?}", args[0]));
    }
    if args.iter().any(|a| matches!(a.as_str(), "-h" | "--help")) {
        println!("{CLI_USAGE}");
        return Ok(true);
    }
    let project_arg = if args.get(1).is_some_and(|arg| arg == "--starter") {
        "--starter"
    } else {
        cli_argument(&args, 1).ok_or("--export-heavy requires a project file or --starter")?
    };
    let destination = std::path::PathBuf::from(cli_argument(&args, 2).ok_or("--export-heavy needs an output folder")?);
    cli_folder("--export-heavy", &destination)?;
    let mut source = export::ExportSource::Pattern;
    let mut pattern_override: Option<usize> = None;
    let mut score_name: Option<String> = None;
    let mut compile_c = false;
    let mut hvcc_path: Option<std::path::PathBuf> = None;
    let mut fill = false;

    let mut idx = 3;
    while idx < args.len() {
        match args[idx].as_str() {
            "--chain" => {
                source = export::ExportSource::Chain;
                idx += 1;
            }
            "--pattern" => {
                let raw = cli_argument(&args, idx + 1).ok_or("--pattern requires a pattern index")?;
                let parsed = if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
                    usize::from_str_radix(hex, 16)
                } else {
                    raw.parse::<usize>()
                }
                .map_err(|_| format!("Invalid pattern index {raw:?}"))?;
                pattern_override = Some(parsed);
                source = export::ExportSource::Pattern;
                idx += 2;
            }
            "--name" => {
                let raw = cli_argument(&args, idx + 1).ok_or("--name requires a score name")?;
                score_name = Some(raw.to_owned());
                idx += 2;
            }
            "--compile-c" => {
                compile_c = true;
                idx += 1;
            }
            "--hvcc" => {
                let raw = cli_argument(&args, idx + 1).ok_or("--hvcc requires an executable path")?;
                cli_file("--hvcc", "an executable file", std::path::Path::new(raw))?;
                hvcc_path = Some(std::path::PathBuf::from(raw));
                compile_c = true;
                idx += 2;
            }
            "--fill" => {
                fill = true;
                idx += 1;
            }
            other => {
                return Err(format!("Unknown --export-heavy flag {other:?}"));
            }
        }
    }

    let mut loaded = if project_arg == "--starter" {
        project::Project {
            bpm: 132.0,
            master_send: 0.25,
            delay_mode: DelayMode::default(),
            bender_params: BenderParams::default(),
            lane_mix: LaneMix::default(),
            lane_patches: calibrated_lane_patches(),
            patterns: starter_pattern_bank(),
            selected_pattern: 0,
            chain: PatternChain::default(),
            samples: core::array::from_fn(|_| None),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: true,
            instruments: Default::default(),
        }
    } else {
        let path = std::path::Path::new(project_arg);
        cli_file("--export-heavy", "a project file", path)?;
        project::load(path)?
    };

    if let Some(pat) = pattern_override {
        if pat >= loaded.patterns.len() {
            return Err(format!(
                "Pattern index {pat} out of range (project has {} patterns)",
                loaded.patterns.len()
            ));
        }
        loaded.selected_pattern = pat;
    }

    let derived_name = score_name.unwrap_or_else(|| {
        destination
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !heavy::sanitize_score_name(s).is_empty())
            .unwrap_or_else(|| "leviathan".to_string())
    });

    let report = heavy::export_heavy_bundle(
        &loaded,
        fill,
        &heavy::HeavyRequest {
            settings: heavy::HeavySettings {
                source,
                score_name: derived_name,
                compile_c,
                hvcc_path,
            },
            destination: destination.clone(),
        },
    )
    .map_err(|err| err.to_string())?;

    println!(
        "Exported Heavy score {} -> {} (CMake: {}, factory: {}, {:.2} BPM, gain {:.2}x)",
        report.namespace,
        destination.display(),
        report.cmake_score_entry,
        report.factory_symbol,
        report.bpm,
        report.recommended_gain
    );
    Ok(true)
}

// Android Terminal can replace Weston's initial landscape output after
// the app maps. Coalesce monitor changes and never retry a denied request
// continuously. Leaving fullscreen manually cancels automatic fitting.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct DesktopFit {
    enabled: bool,
    started: bool,
    retry: bool,
    monitor: Option<egui::Vec2>,
    deadline: Option<f64>,
}

#[cfg(target_os = "linux")]
impl DesktopFit {
    fn update(&mut self, ctx: &egui::Context) {
        let (monitor, full, now) = ctx.input(|i| {
            (i.viewport().monitor_size, i.viewport().fullscreen.unwrap_or(false), i.time)
        });
        let clicked = ctx.data_mut(|d| d.remove_temp::<bool>(egui::Id::new("lev-window-toggle"))).unwrap_or(false);
        let size = ctx.data_mut(|d| d.remove_temp::<egui::Vec2>(egui::Id::new("lev-window-size")));
        if let Some(size) = size {
            self.enabled = false;
            self.deadline = None;
            let bounds = monitor.map_or(size, |m| m - egui::vec2(32.0, 96.0));
            let size = size.min(bounds).max(egui::vec2(640.0, 480.0));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        } else if clicked || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F11)) {
            self.started = true;
            self.enabled = !full;
            self.monitor = monitor;
            self.deadline = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
        } else if self.enabled {
            if !self.started || self.monitor != monitor {
                self.started = true;
                self.retry = false;
                self.monitor = monitor;
                self.deadline = Some(now + 0.5);
            }
            if let Some(deadline) = self.deadline {
                if now >= deadline {
                    // Terminal may discard the initial request while mapping.
                    self.deadline = (!self.retry).then_some(now + 1.25);
                    self.retry = true;
                    if !full {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                    }
                }
                if let Some(next) = self.deadline {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(next - now));
                }
            }
        }
    }
}

#[cfg(not(target_os = "android"))]
pub fn run_desktop() -> eframe::Result<()> {
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 840.0])
        .with_min_inner_size([640.0, 480.0])
        .with_drag_and_drop(true);
    let options = eframe::NativeOptions {
        viewport,
        ..eframe::NativeOptions::default()
    };
    run_tracker(options)
}

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default().with_tag("Leviathan").with_max_level(log::LevelFilter::Info),
    );
    std::panic::set_hook(Box::new(|info| log::error!("{info}")));
    let backend = option_env!("LEVIATHAN_ANDROID_BACKEND").unwrap_or("auto");
    let renderer = if backend == "glow" {
        eframe::Renderer::Glow
    } else {
        eframe::Renderer::Wgpu
    };
    let mut options = eframe::NativeOptions {
        renderer,
        android_app: Some(app),
        ..eframe::NativeOptions::default()
    };
    use eframe::wgpu;
    let backends = match backend {
        "vulkan" => wgpu::Backends::VULKAN,
        "gl" => wgpu::Backends::GL,
        _ => wgpu::Backends::VULKAN | wgpu::Backends::GL,
    };
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends = backends;
    }
    log::info!("NativeActivity entered; renderer preference: {backend}");
    if let Err(error) = run_tracker(options) {
        log::error!("Could not launch Leviathan: {error}");
    }
}

fn run_tracker(options: eframe::NativeOptions) -> eframe::Result<()> {
    #[cfg(target_os = "android")]
    let android_app = options.android_app.clone();
    eframe::run_native(
        "Leviathan -- Rust A/V Tracker",
        options,
        Box::new(move |cc| {
            let app = LeviathanApp::new(cc);
            #[cfg(target_os = "linux")]
            let app = {
                let mut app = app;
                app.display_fit.enabled = std::env::var("LEVIATHAN_FULLSCREEN").as_deref() == Ok("1");
                app
            };
            #[cfg(target_os="linux")]
            let app = if let Some(path) = std::env::var_os("LEVIATHAN_CANVAS_PROJECT") {
                let mut app = app;
                app.install_project(project::load(std::path::Path::new(&path)).map_err(std::io::Error::other)?);
                #[cfg(target_os="linux")]
                if std::env::var_os("LEV_SC_PORT").is_some() {
                    app.sc_session = Some(app.project_generation);
                }
                app
            } else { app };
            #[cfg(target_os = "linux")]
            let app = if app._audio_stream.as_ref().is_some_and(|s| s.is::<audio::PendingJack>()) {
                let mut app = app;
                let pending = app._audio_stream.take().unwrap().downcast::<audio::PendingJack>().unwrap();
                for command in app.patch_studio_ui.poll_plugins(&cc.egui_ctx, app.audio_sample_rate, true) {
                    app.send_audio(command);
                }
                app._audio_stream = Some(pending().map_err(std::io::Error::other)?);
                app
            } else { app };
            #[cfg(target_os = "linux")]
            let app = if std::env::var_os("LEVIATHAN_CANVAS_PROJECT").is_some() {
                let mut app = app;
                if std::env::var("PULSE_SINK").as_deref()==Ok("lev_sc_cal") && std::env::var_os("LEV_SC_AUTOPLAY").is_some() {
                    #[cfg(debug_assertions)]
                    if let Some(sync)=std::env::var_os("LEV_SC_SYNC") {
                        let ready=std::path::Path::new(&sync);
                        for _ in 0..500 {
                            if ready.exists() {break;}
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        assert!(ready.exists(), "isolated SC mixer did not connect");
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    let target = if std::env::var("LEV_SC_CHAIN").as_deref() == Ok("1")
                        && !app.chain.as_slice().is_empty()
                    {
                        LaunchTarget::Chain
                    } else {
                        LaunchTarget::Pattern(app.selected_pattern)
                    };
                    app.perform(PerformanceSource::Manual, PerformanceAction::Launch(target));
                    app.perform(PerformanceSource::Manual, PerformanceAction::Play(true));
                }
                app
            } else {app};
            #[cfg(target_os = "android")]
            let app = {
                let mut app = app;
                app.system_bars = android_app.clone().map(system_bars::SystemBars::new);
                app.android_orientation = android_app.clone().map(|app|
                    android_orientation::Orientation::new(app, &cc.egui_ctx));
                app.android_files = android_app.map(android_files::Files::new);
                app
            };
            Ok(Box::new(app))
        }),
    )
}

/// The default lane machines with their calibrated factory patches.
fn calibrated_lane_patches() -> [LanePatch; NUM_LANES] {
    default_lane_patches().map(|patch| LanePatch::for_machine_with_calibration(patch.machine))
}

fn init_box<T>(
    init: impl FnOnce(&mut std::mem::MaybeUninit<T>) -> &mut T,
) -> Box<T> {
    let mut value = Box::<T>::new_uninit();
    let dest = value.as_mut_ptr();
    assert!(std::ptr::eq(dest, init(&mut value)));
    // SAFETY: init returned an initialized T at the box's address.
    unsafe { value.assume_init() }
}

fn boxed_rack(sample_rate: f32) -> Box<leviathan_dsp::SynthRack> {
    init_box(|slot| leviathan_dsp::SynthRack::init(slot, sample_rate))
}

// Leave 128 KiB below the smaller 512 KiB platform stack budget.
#[cfg(test)]
const SMALL_STACK_BYTES: usize = 384 * 1024;

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers};
    use leviathan_core::PlaybackRate;

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn tap(key_code: Key, modifiers: Modifiers) -> Vec<Event> {
        let press = key(key_code, modifiers);
        let mut release = press.clone();
        if let Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        vec![press, release]
    }

    fn frame(ctx: &egui::Context, app: &mut LeviathanApp, events: Vec<Event>) -> egui::FullOutput {
        frame_at(ctx, app, egui::vec2(1280.0, 840.0), events)
    }

    fn frame_at(
        ctx: &egui::Context,
        app: &mut LeviathanApp,
        size: egui::Vec2,
        events: Vec<Event>,
    ) -> egui::FullOutput {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                size,
            )),
            events,
            ..egui::RawInput::default()
        };
        eframe::App::raw_input_hook(app, ctx, &mut input);
        ctx.run(input, |ctx| {
            eframe::App::update(app, ctx, &mut eframe::Frame::_new_kittest());
        })
    }


    #[cfg(target_os = "linux")]
    #[test]
    fn docking_waits_for_stable_size_and_respects_windowed_mode() {
        let ctx = egui::Context::default();
        let mut fit = DesktopFit { enabled: true, ..Default::default() };
        let mut tick = |time: f64, width: f32, full: bool| {
            let mut input = egui::RawInput { time: Some(time), ..Default::default() };
            let view = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            view.fullscreen = Some(full);
            view.monitor_size = Some(egui::vec2(width, 800.0));
            let out = ctx.run(input, |ctx| fit.update(ctx));
            out.viewport_output[&egui::ViewportId::ROOT].commands.iter().find_map(|cmd| match cmd {
                egui::ViewportCommand::Fullscreen(on) => Some(*on),
                _ => None,
            })
        };
        assert_eq!(tick(0.0, 960.0, false), None);
        assert_eq!(tick(0.4, 1382.0, false), None);
        assert_eq!(tick(0.6, 1382.0, false), None);
        assert_eq!(tick(1.0, 1382.0, false), Some(true));
        assert_eq!(tick(1.5, 1382.0, true), None);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("lev-window-toggle"), true));
        assert_eq!(tick(1.6, 1382.0, true), Some(false));
        assert_eq!(tick(2.0, 960.0, false), None);
        assert_eq!(tick(3.0, 960.0, false), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unknown_monitor_retries_once_and_window_preset_cancels_fit() {
        let ctx = egui::Context::default();
        let mut fit = DesktopFit { enabled: true, ..Default::default() };
        for (time, expected) in [(0.0, false), (0.6, true), (1.0, false), (2.0, true), (5.0, false)] {
            let input = egui::RawInput { time: Some(time), ..Default::default() };
            let out = ctx.run(input, |ctx| fit.update(ctx));
            let cmds = &out.viewport_output[&egui::ViewportId::ROOT].commands;
            assert_eq!(cmds.iter().any(|cmd| matches!(cmd, egui::ViewportCommand::Fullscreen(true))), expected);
        }
        fit.deadline = Some(5.1);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("lev-window-size"), egui::vec2(1280.0, 720.0)));
        let mut input = egui::RawInput { time: Some(6.0), ..Default::default() };
        input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().monitor_size = Some(egui::vec2(1100.0, 800.0));
        let out = ctx.run(input, |ctx| fit.update(ctx));
        assert!(!fit.enabled && fit.deadline.is_none());
        assert!(out.viewport_output[&egui::ViewportId::ROOT].commands.iter().any(|cmd|
            matches!(cmd, egui::ViewportCommand::InnerSize(s) if *s == egui::vec2(1068.0, 704.0))));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn f11_toggles_the_main_desktop_viewport() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        for full in [false, true] {
            let mut input = egui::RawInput {
                events: tap(Key::F11, Modifiers::NONE),
                ..Default::default()
            };
            input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().fullscreen = Some(full);
            eframe::App::raw_input_hook(&mut app, &ctx, &mut input);
            let output = ctx.run(input, |ctx| {
                eframe::App::update(&mut app, ctx, &mut eframe::Frame::_new_kittest());
            });
            assert!(output.viewport_output[&egui::ViewportId::ROOT].commands.iter()
                .any(|cmd| matches!(cmd, egui::ViewportCommand::Fullscreen(on) if *on != full)));
        }
    }

    #[test]
    fn studio_select_search_and_audition_leave_pattern_intact() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let (tx, mut rx) = rtrb::RingBuffer::new(128);
        app.audio = AudioControl::new(tx);
        app.offline_player = None;
        app.patterns[0] = Pattern::default();
        app.cursor.select(0, 2, SubColumn::Note, false);
        app.lane_patches[0] = LanePatch::for_machine(MachineKind::KickDrum);
        app.patterns[0].lanes[0][2].lock.machine = MachineKind::SubBass as i16;
        let before = app.patterns[0].lanes;
        frame(&ctx, &mut app, vec![]);
        click_text(&ctx, &mut app, "Studio");
        click_text(&ctx, &mut app, "Kick Drum");
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, vec![Event::Text("wav bank".into())]);
        let output = frame(&ctx, &mut app, vec![]);
        let visible = |label| output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == label));
        assert!(visible("VarSampler") && !visible("4-Op FM"));
        click_text(&ctx, &mut app, "VarSampler");
        assert_eq!(app.lane_patches[0].machine, MachineKind::VarSampler);
        click_text(&ctx, &mut app, "Hear C-4");
        let commands: Vec<_> = std::iter::from_fn(|| rx.pop().ok()).collect();
        assert_eq!(commands.iter().filter(|msg| matches!(msg, AudioCommand::PreviewStep { lane: 0, cell }
            if cell.active && cell.midi == 60 && cell.lock.machine == -1)).count(), 1);
        assert_eq!(before, app.patterns[0].lanes);
        assert_eq!((app.cursor.lane, app.cursor.row), (0, 2));
        assert_eq!(app.histories[0].undo_len(), 0);
    }

    #[test]
    fn studio_drop_wav_assigns_only_on_request_and_survives_project_reload() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.cursor.select(0, 0, SubColumn::Note, false);
        app.lane_patches[0] = LanePatch::for_machine(MachineKind::VarSampler);
        app.lane_patches[0].params[3] = 0.0;
        app.patterns[0].lanes[0][0].lock.mask = 1 << 3;
        let before = app.patterns[0].lanes[0][0];
        frame(&ctx, &mut app, vec![]);
        click_text(&ctx, &mut app, "Studio");
        let open = format!("Open bank B0 · {}", app.sampler_ui.bank_label(0).unwrap());
        click_text(&ctx, &mut app, &open);
        assert_eq!(app.deck, Deck::Samples);
        assert!(!app.show_waveform && !app.show_kit);
        click_text(&ctx, &mut app, "B3");
        let mut wav = wav::StereoWav::new(Vec::new(), wav::WavEncoding::Pcm16, 48000, 64).unwrap();
        for n in 0..64 {
            wav.write_frame([(n as f32 * 0.2).sin() * 0.4; 2]).unwrap();
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 840.))),
            dropped_files: vec![egui::DroppedFile {
                name: "test.wav".into(), bytes: Some(wav.finish().unwrap().into()), ..Default::default()
            }],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| eframe::App::update(&mut app, ctx, &mut eframe::Frame::_new_kittest()));
        assert_eq!(app.sampler_ui.bank_label(3), Some("test.wav"));
        assert_eq!(app.sampler_ui.lane_bank(&app.lane_patches[0]), 0);
        click_text(&ctx, &mut app, "Use B3 · test.wav on lane 1");
        let saved = app.project_snapshot();
        app.install_project(saved);
        assert_eq!(app.sampler_ui.lane_bank(&app.lane_patches[0]), 3);
        assert_eq!(app.sampler_ui.bank_label(3), Some("test.wav"));
        assert_eq!(app.patterns[0].lanes[0][0], before);
    }

    #[test]
    fn studio_lane_delay_is_connected_and_undoable() {
        use leviathan_dsp::patchbay::{PatchSource, PatchDest};
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.cursor.select(3, 0, SubColumn::Note, false);
        frame(&ctx, &mut app, vec![]);
        click_text(&ctx, &mut app, "Studio");
        click_text(&ctx, &mut app, "Open modular patchbay");
        let before = app.patch_studio_ui.graph;
        click_text(&ctx, &mut app, "Start with delay on lane 4");
        let graph = &app.patch_studio_ui.graph;
        assert!(graph.enabled);
        assert_eq!((graph.node_count, graph.cable_count), (1, 2));
        assert_eq!(graph.cables[0].source, PatchSource::LaneAudio(3));
        assert_eq!(graph.cables[1].dest, PatchDest::LaneAudioReturn(3));
        assert!(leviathan_dsp::patchbay::validate_runtime(graph).is_ok());
        click_text(&ctx, &mut app, "Undo patch");
        assert_eq!(app.patch_studio_ui.graph, before);
    }

    #[test]
    fn desktop_workspaces_follow_editor_and_preserve_the_score() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.patterns[0] = Pattern::default();
        app.cursor.select(0, 0, SubColumn::Note, false);
        frame(&ctx, &mut app, vec![]);
        frame(&ctx, &mut app, tap(Key::Q, Modifiers::NONE));
        let notes = app.patterns[0].lanes;
        assert!(notes[0][0].active);
        let cursor = (app.cursor.lane, app.cursor.row);
        for (label, deck) in [
            ("Studio", Deck::Voice), ("Samples", Deck::Samples), ("Routing", Deck::Routing),
            ("Lane sound", Deck::Voice), ("Mixer", Deck::Mixer), ("Visuals", Deck::Scene),
            ("Song", Deck::Song), ("Performance", Deck::Performance), ("Tracker", Deck::Voice),
            ("Grid", Deck::Grid), ("Step editor", Deck::Voice), ("Output", Deck::Output),
        ] {
            click_text(&ctx, &mut app, label);
            assert_eq!(app.deck, deck, "{label}");
            if deck == Deck::Voice {
                assert_eq!(app.edit_lane_patch, matches!(label, "Studio" | "Lane sound"));
            }
            assert_eq!(editing_history::scope(&ctx) == editing_history::Scope::Song, deck == Deck::Song);
            assert_eq!(app.patterns[0].lanes, notes);
            assert_eq!((app.cursor.lane, app.cursor.row), cursor);
        }
        click_text(&ctx, &mut app, "Export…");
        assert!(app.export_ui.dialog_open());
    }

    #[test]
    fn desktop_workspace_tabs_fit_and_leave_transport_visible() {
        for width in [800.0, 1024.0, 1280.0, 1600.0] {
            let ctx = egui::Context::default();
            let mut app = offline_app(&ctx);
            let size = egui::vec2(width, 720.0);
            frame_at(&ctx, &mut app, size, vec![]);
            let output = frame_at(&ctx, &mut app, size, vec![]);
            for label in ["Tracker", "Studio", "Mixer", "Visuals", "Song", "Performance", "Output", "Play", "Pat 00", "CLK"] {
                assert!(output.shapes.iter().any(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        let rect = t.visual_bounding_rect();
                        rect.right() <= width && rect.top() >= 0.0 && s.clip_rect.contains_rect(rect)
                    }
                    _ => false,
                }), "{label} clipped at {width}");
            }
        }
    }

    #[test]
    fn performance_actions_preserve_edit_cursor_and_protect_queued_launches() {
        use performance::{Action::*, Source::*};
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.patterns = vec![Pattern::default(); 3];
        app.chain = Default::default();
        app.selected_pattern = 2;
        let cursor = (app.cursor.lane, app.cursor.row);
        assert!(!app.perform(Manual, Launch(LaunchTarget::Chain)));
        assert!(!app.perform(Controller, Launch(LaunchTarget::Pattern(3))));
        assert!(app.perform(Controller, Launch(LaunchTarget::Pattern(1))));
        let from = app.feedback().song;
        assert_eq!(from.pattern, 1);
        assert!(!app.perform(Observer(from), Launch(LaunchTarget::Pattern(0))));
        assert!(app.perform(Controller, Play(true)));
        assert!(!app.perform(Observer(from), ToggleFill));
        assert!(app.perform(Manual, Launch(LaunchTarget::Pattern(2))));
        assert!(!app.perform(Observer(from), Launch(LaunchTarget::Pattern(0))));
        let state = app.feedback();
        assert_eq!(state.song.pattern, 1);
        assert_eq!(state.song.queued, Some(LaunchTarget::Pattern(2)));
        assert_eq!(app.selected_pattern, 2);
        assert_eq!((app.cursor.lane,app.cursor.row),cursor);
        assert!(app.perform(Controller, ToggleFill));
        assert!(app.offline_player.as_ref().unwrap().evaluator.fill_active);
        assert!(app.perform(Manual, TogglePlay));
        assert!(!app.playing);
    }

    #[test]
    fn performance_actions_reject_invalid_addresses_and_send_morph_in_order() {
        use performance::{Action::*, Source::*};
        use crate::lane_mix::LaneMixAction;
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let (tx, mut rx) = rtrb::RingBuffer::new(16);
        app.audio = AudioControl::new(tx);
        app.offline_player = None;
        assert!(!app.perform(Controller, Mix(LaneMixAction::Mute(NUM_LANES))));
        assert!(!app.perform(Controller, Pair(8,1)));
        assert!(!app.perform(Controller, Morph(f32::NAN)));
        assert!(rx.pop().is_err());
        app.perform(Controller, SnapshotA(3));
        app.perform(Controller, SnapshotB(7));
        app.perform(Controller, Morph(2.0));
        assert!(matches!(rx.pop(), Ok(AudioCommand::SetMorphPair {a:3,..})));
        assert!(matches!(rx.pop(), Ok(AudioCommand::SetMorphPair {a:3,b:7})));
        assert!(matches!(rx.pop(), Ok(AudioCommand::SetMorphValue(1.0))));
        assert_eq!(app.instruments.performance_morph.live_morph,1.);
    }

    #[test]
    fn performance_pads_and_hardware_free_burst_share_transport() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.deck = Deck::Performance;
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/first-session.leviathan.json");
        app.install_project(project::load(&path).unwrap());
        app.select_pattern(0);
        frame(&ctx,&mut app,vec![]);
        click_text(&ctx,&mut app,"P01");
        assert_eq!(app.latest_song.pattern,1);
        assert_eq!(app.selected_pattern,0);
        click_text(&ctx,&mut app,"M3");
        click_text(&ctx,&mut app,"S2");
        assert_eq!((app.feedback().muted,app.feedback().solo),(4,2));
        click_text(&ctx,&mut app,"Clear mutes and solos");
        assert_eq!((app.feedback().muted,app.feedback().solo),(0,0));
        click_text(&ctx,&mut app,"Play");
        click_text(&ctx,&mut app,"Test end of burst");
        assert_eq!(app.feedback().song.queued,Some(LaunchTarget::Pattern(0)));
        assert!(!app.midi.observer.armed());
        let player = app.offline_player.as_mut().unwrap();
        for _ in 0..(OFFLINE_CLOCK_HZ as usize * 30) {
            player.step_sample(&app.patterns);
            if player.status().queued.is_none() { break; }
        }
        assert_eq!(player.status().pattern, 0);
        assert_eq!(player.status().queued, None);
    }

    #[test]
    fn performance_marked_selection_preserves_gestures_and_can_be_reused() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.deck = Deck::Performance;
        app.chain = PatternChain::default();
        app.take.toggle();
        for number in 1..=5 {
            app.offline_pass.start(Default::default(), 255, false);
            app.take.observe(app.offline_pass, true, &app.chain);
            if number == 2 || number == 4 {
                assert!(app.perform(PerformanceSource::Controller, PerformanceAction::ToggleMark));
            }
            if number == 4 {
                let state = gestures::State { morph: 0.7, pair: [0, 1], muted: 3, fill: true };
                app.offline_pass.update(Default::default(), false, 500_000_000, state);
                app.take.observe(app.offline_pass, true, &app.chain);
            }
        }
        app.take.toggle();
        frame(&ctx, &mut app, vec![]);
        click_text(&ctx, &mut app, "Between marks");
        click_text(&ctx, &mut app, "Use as song");
        assert_eq!(app.deck, Deck::Song);
        assert_eq!(app.chain.passes().count(), 3);
        assert_eq!(app.chain.entry_overrides(0).unwrap().repeats, 2);
        let id = app.chain.entry_overrides(1).unwrap().gestures;
        let track = &app.instruments.gestures[id as usize - 1];
        assert_eq!(track[1].at, 500_000_000);
        assert_eq!(track[1].state.muted, 3);
        assert!(track[1].state.fill);
        app.step_chain_history(editing_history::Action::Undo);
        assert!(app.chain.as_slice().is_empty());
        app.step_chain_history(editing_history::Action::Redo);
        app.deck = Deck::Performance;
        click_text(&ctx, &mut app, "All passes");
        click_text(&ctx, &mut app, "Append to song");
        assert_eq!(app.chain.passes().count(), 8);
        assert!(app.take.toggle());
    }

    #[test]
    fn performance_take_uses_played_order_and_commits_as_one_song_edit() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/first-session.leviathan.json");
        app.install_project(project::load(&path).unwrap());
        app.deck = Deck::Performance;
        let before = app.chain;
        frame(&ctx,&mut app,vec![]);
        click_text(&ctx,&mut app,"P01");
        click_text(&ctx,&mut app,"Capture performance");
        click_text(&ctx,&mut app,"Play");
        assert!(app.take.active);
        click_text(&ctx,&mut app,"P00");
        app.commit_take(false);
        assert_eq!(app.chain,before);
        app.set_playing(false);
        frame(&ctx,&mut app,vec![]);
        assert!(!app.take.active);
        click_text(&ctx,&mut app,if before.as_slice().is_empty() {"Use as song"} else {"Replace song"});
        assert_eq!(app.deck,Deck::Song);
        assert_eq!(app.chain.as_slice(),&[1]);
        assert_eq!(app.latest_song.chain_entry,Some(0));
        app.step_chain_history(editing_history::Action::Undo);
        assert_eq!(app.chain,before);
        app.step_chain_history(editing_history::Action::Redo);
        assert_eq!(app.chain.as_slice(),&[1]);
    }

    fn offline_app(ctx: &egui::Context) -> LeviathanApp {
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        LeviathanApp::with_audio(&cc, |_, _, _, _, _| Err("Offline test clock".to_string()))
    }

    #[test]
    fn eight_lane_project_round_trips_on_a_small_stack() {
        use leviathan_core::control::{ControlOp, ControlTarget, MAX_CONTROL_LANES};

        let input = std::env::temp_dir().join(format!("leviathan-small-stack-input-{}.json", std::process::id()));
        let output = input.with_extension("roundtrip.json");

        // Prepare the source on the test harness stack so the limited thread
        // measures the normal open, snapshot and save path.
        let mut source = offline_app(&egui::Context::default()).project_snapshot();
        source.lane_mix.mix_buses.strips[1].resonators = leviathan_dsp::resonators::Bank::EXCHANGE;
        let pattern = &mut source.patterns[0];
        pattern.length = leviathan_core::ROWS_PER_PATTERN;
        for (index, lane) in pattern.lanes.iter_mut().enumerate() {
            for (row, cell) in lane.iter_mut().enumerate() {
                cell.active = true;
                cell.midi = 24 + index as u8 + row as u8;
            }
        }
        for (index, lane) in pattern.controls.lanes.iter_mut().enumerate() {
            lane.enabled = true;
            lane.target = ControlTarget::Mixer { lane: index as u8, parameter: leviathan_dsp::control::MIXER_LEVEL };
            for cell in &mut lane.cells {
                cell.op = ControlOp::Lfo;
                cell.beats = 0.75;
                cell.centre = 0.5;
                cell.depth = 0.25;
            }
        }
        let samples = vec![100_i16; leviathan_dsp::sampler::MAX_WAVE_LEN];
        source.samples[0] = Some(wav::DecodedWav {
            name: "fixture.wav".into(),
            peaks: wav::sample_peaks(&samples),
            c4_rate_hz: 48_000.0,
            original_frames: samples.len(),
            original_sr: 48_000,
            samples: samples.into(),
        });
        project::save(&input, source).unwrap();

        std::thread::Builder::new()
            .name("small-stack-project-roundtrip".into())
            .stack_size(SMALL_STACK_BYTES)
            .spawn(move || {
                let mut app = offline_app(&egui::Context::default());
                app.install_project(project::load(&input).unwrap());
                let snapshot = app.project_snapshot();
                project::save(&output, snapshot).unwrap();
                let reloaded = project::load(&output).unwrap();
                assert_eq!(reloaded.lane_mix.mix_buses.strips[1].resonators, leviathan_dsp::resonators::Bank::EXCHANGE);
                let pattern = &reloaded.patterns[0];
                assert_eq!(pattern.lanes.len(), NUM_LANES);
                assert_eq!(pattern.controls.lanes.len(), MAX_CONTROL_LANES);
                assert_eq!(pattern.lanes[NUM_LANES - 1][leviathan_core::ROWS_PER_PATTERN - 1].midi, 94);
                assert_eq!(pattern.controls.lanes[MAX_CONTROL_LANES - 1].cells[leviathan_core::ROWS_PER_PATTERN - 1].op, ControlOp::Lfo);
                let sample = reloaded.samples[0].as_ref().unwrap();
                assert_eq!(sample.samples.len(), leviathan_dsp::sampler::MAX_WAVE_LEN);
                assert!(sample.samples.iter().all(|&value| value == 100));
                std::fs::remove_file(input).unwrap();
                std::fs::remove_file(output).unwrap();
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn default_project_centers_mono_audio_on_every_lane() {
        use leviathan_dsp::LaneChannel;

        let project = offline_app(&egui::Context::default()).project_snapshot();
        let channels = project.lane_mix.dsp_channels();
        assert_eq!(channels, [LaneChannel {
            level: 0.7642,
            pan: 0.0,
            delay_send: 0.0,
            fx_send: 0.0,
        }; NUM_LANES]);
        assert_eq!(project.master_send, 0.0);
        assert_eq!(project.instruments.echo.echo_mix, 0.0);
        assert_eq!(project.instruments.echo.spread, 0.0);

        let mut rack = crate::boxed_rack(48_000.0);
        rack.set_lane_channels(channels);
        rack.set_lane_patches([LanePatch::for_machine(MachineKind::KickDrum); NUM_LANES]);
        rack.reset_master(project.master_send);
        let cv = CvFrame {
            gate_v: [10.0; NUM_LANES],
            velocity_v: [10.0; NUM_LANES],
            ..CvFrame::default()
        };
        let mut stems = [[0.0; 2]; NUM_LANES];
        let mut audible = [false; NUM_LANES];
        for _ in 0..256 {
            let (left, right) = rack.render_stereo_with_stems(&cv, &mut stems);
            assert_eq!(left, right);
            for (lane, [left, right]) in stems.into_iter().enumerate() {
                assert_eq!(left, right, "lane {}", lane + 1);
                audible[lane] |= left != 0.0;
            }
        }
        assert!(audible.into_iter().all(|on| on));
    }

    #[test]
    fn midi_output_successful_project_open_disarms_without_saving_device_settings() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let config = midi_output::Config {
            clock: true,
            channels: [Some(0), Some(1), None, None, None, None, None, None],
            offset_ms: 17,
        };
        app.midi_output.test_arm(config);
        app.playing = true;
        let path = std::env::temp_dir().join(format!("leviathan-midi-output-open-{}.json", std::process::id()));
        project::save(&path, app.project_snapshot()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(saved.get("midi_output").is_none());
        assert!(saved.get("instruments").and_then(|value| value.get("midi_output")).is_none());

        let generation = app.project_generation;
        app.apply_project_action(ProjectAction::Open(path.clone()));
        assert_eq!(app.project_generation, generation + 1);
        assert!(!app.playing);
        assert!(!app.midi_output.test_armed());
        assert_eq!(app.midi_output.test_config(), config, "session choices remain available for rearming");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn midi_output_failed_project_open_preserves_the_current_session() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.midi_output.test_arm(midi_output::Config { clock: true, ..Default::default() });
        app.playing = true;
        let generation = app.project_generation;
        let path = std::env::temp_dir().join(format!("leviathan-midi-output-invalid-{}.json", std::process::id()));
        std::fs::write(&path, b"{invalid project}").unwrap();
        app.apply_project_action(ProjectAction::Open(path.clone()));
        assert_eq!(app.project_generation, generation);
        assert!(app.playing);
        assert!(app.midi_output.test_armed());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn midi_output_waits_for_pause_and_project_audio_acknowledgment_before_rearming() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.midi_output.test_arm(midi_output::Config { clock: true, ..Default::default() });
        app.midi_output.disarm();
        app.midi_output_audio_generation = Some(app.project_generation);
        app.play_request = 2;
        app.applied_play_request = 1;
        assert!(!app.midi_output.test_try_arm(app.midi_output_transport_settled()),
            "UI pause must be acknowledged by audio before arming");
        app.applied_play_request = 2;
        assert!(app.midi_output.test_try_arm(app.midi_output_transport_settled()));

        let previous_generation = app.project_generation;
        app.install_project(app.project_snapshot());
        assert!(!app.midi_output.test_try_arm(app.midi_output_transport_settled()),
            "newly loaded project must reach audio before arming");
        app.midi_output_audio_generation = Some(previous_generation);
        assert!(!app.midi_output.test_try_arm(app.midi_output_transport_settled()),
            "stale audio telemetry cannot acknowledge the new project");
        app.midi_output_audio_generation = Some(app.project_generation);
        assert!(app.midi_output.test_try_arm(app.midi_output_transport_settled()));
    }

    #[test]
    fn optical_scanner_and_guides_follow_audio_telemetry_without_changing_saved_knobs() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.offline_player = None;
        app.deck = Deck::Scene;
        app.instruments.optical_reader = project::OpticalReaderSettings {
            enabled: true, mode: project::OpticalReaderMode::Hybrid,
            slit_x: 0.2, slit_spread: 0.04, threshold: 0.2,
            ..Default::default()
        };
        let base = app.instruments.optical_reader;
        let effective = project::OpticalReaderSettings {
            slit_x: 0.73, slit_spread: 0.2, threshold: 0.8, ..base
        };
        let (mut tel_tx, tel_rx) = rtrb::RingBuffer::new(8);
        app.tel_rx = tel_rx;
        let mut reference = FeedbackViewport::new_software();
        reference.set_optical_scan(effective.scan_config());
        let mut base_view = FeedbackViewport::new_software();
        base_view.set_optical_scan(base.scan_config());
        let reference_ctx = egui::Context::default();
        let scope = leviathan_gpu::AudioScopeSnapshot::default();
        let mut differs_from_base = false;
        let mut guides_checked = false;
        for step in 0..4 {
            let now = step as f64 / 60.0;
            let cv = CvFrame {
                gate_v: [10.0, 10.0, 0.0, 10.0, 0.0, 0.0, 0.0, 0.0],
                feedback_v: 7.5, z_v: 6.0, beat: now, ..Default::default()
            };
            assert!(tel_tx.push(audio::AudioTelemetry {
                generation: app.project_generation, cv, optical: effective.to_dsp_params(),
                ..Default::default()
            }).is_ok());
            let output = ctx.run(egui::RawInput {
                time: Some(now),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 840.0))),
                ..Default::default()
            }, |ctx| eframe::App::update(&mut app, ctx, &mut eframe::Frame::_new_kittest()));
            reference.render_frame(&reference_ctx, now, &cv, &scope, None);
            base_view.render_frame(&reference_ctx, now, &cv, &scope, None);
            let actual = app.viewport.latest_optical_scan().expect("real scanner ran");
            let expected = reference.latest_optical_scan().unwrap();
            let unchanged = base_view.latest_optical_scan().unwrap();
            assert_eq!(actual.left, expected.left);
            assert_eq!(actual.right, expected.right);
            assert_eq!(actual.contour_points, expected.contour_points);
            differs_from_base |= actual.left != unchanged.left || actual.right != unchanged.right;
            assert_eq!(app.instruments.optical_reader, base, "saved knob values remain authored values");
            let color = egui::Color32::from_rgba_unmultiplied(240, 178, 72, 185);
            let guides: Vec<_> = output.shapes.iter().filter_map(|shape| match &shape.shape {
                egui::Shape::LineSegment { points, stroke } if stroke.color == color => Some(*points),
                _ => None,
            }).collect();
            if guides.len() == 2 {
                let field_width = (guides[0][1].y - guides[0][0].y) * 16.0 / 9.0;
                assert!(((guides[1][0].x - guides[0][0].x).abs() - field_width * 0.4).abs() < 1.0);
                guides_checked = true;
            }
        }
        assert!(differs_from_base, "the telemetry must change the extracted optical waveform");
        assert!(guides_checked, "both scanner guides use the effective separation");
    }

    #[test]
    #[cfg(not(target_os = "android"))]
    fn optical_cli_warns_on_validate_and_rejects_both_exports_without_output() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.instruments.optical_reader.enabled = true;
        let root = std::env::temp_dir().join(format!("leviathan-optical-cli-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let project_path = root.join("live-optical.leviathan.json");
        project::save(&project_path, app.project_snapshot()).unwrap();
        let report = cli_parity::validate_project_file(&project_path).unwrap();
        assert!(report.ok, "live optical remains valid for native playback");
        assert!(report.warnings.iter().any(|warning| warning.code == "live_optical_export_unavailable"
            && warning.message.contains("Keep capture")));
        for (flag, output) in [("--render-wav", "must-not-create.wav"), ("--export-heavy", "must-not-create-heavy")] {
            let destination = root.join(output);
            let error = try_run_cli([flag.into(), project_path.to_string_lossy().into_owned(),
                destination.to_string_lossy().into_owned()]).unwrap_err();
            assert!(error.contains(export::LIVE_OPTICAL_EXPORT_MESSAGE), "{error}");
            assert!(!destination.exists());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn capture_review_publishes_only_after_keep_and_discard_preserves_the_existing_take() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.offline_player = None;
        let (tx, mut rx) = rtrb::RingBuffer::new(16);
        app.audio = AudioControl::new(tx);
        let original = Take::new(48_000, vec![[100, -300]; 16]).unwrap();
        app.instruments.take = Some(original.clone());
        for keep in [false, true] {
            let candidate = Take::new(48_000, vec![[700, -900]; 16]).unwrap();
            app.capture_review.arm(app.project_generation, leviathan_dsp::CaptureTap::Master, None, &app.instruments);
            app.capture_review.finish(app.project_generation, candidate.clone()).unwrap();
            assert!(rx.pop().is_err(), "recording alone does not install the candidate");
            app.apply_capture_review(if keep { capture_review::Action::Keep } else { capture_review::Action::Discard });
            if keep {
                assert!(matches!(rx.pop(), Ok(AudioCommand::InstallTake(take)) if Arc::ptr_eq(&take, &candidate)));
                assert!(Arc::ptr_eq(app.instruments.take.as_ref().unwrap(), &candidate));
            } else {
                assert!(Arc::ptr_eq(app.instruments.take.as_ref().unwrap(), &original));
            }
            assert!(matches!(rx.pop(), Ok(AudioCommand::StopAudition)));
            assert!(rx.pop().is_err());
        }
    }

    #[test]
    fn history_shortcuts_follow_song_patch_and_tracker_without_crossing_scopes() {
        for passes in [1, 2] {
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::new(passes).unwrap());
            let mut app = offline_app(&ctx);
            app.deck = Deck::Grid;
            app.cursor.select(0, 0, SubColumn::Note, false);
            let original_pattern = app.patterns[0].clone();
            frame(&ctx, &mut app, Vec::new());
            frame(&ctx, &mut app, Vec::new());
            frame(&ctx, &mut app, tap(Key::Q, Modifiers::NONE));
            let written = app.patterns[0].clone();
            assert_ne!(written.lanes[0][0], original_pattern.lanes[0][0]);
            frame(&ctx, &mut app, tap(Key::F7, Modifiers::NONE));
            click_text(&ctx, &mut app, "Add 00");
            assert_eq!(editing_history::scope(&ctx), editing_history::Scope::Song);
            assert_eq!(app.chain.as_slice(), &[0]);
            frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
            assert!(app.chain.as_slice().is_empty());
            assert_eq!(app.patterns[0].lanes, written.lanes);
            frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT));
            assert_eq!(app.chain.as_slice(), &[0]);
            let header = format!("1 {}", app.lane_patches[0].machine.short_name());
            click_text(&ctx, &mut app, &header);
            assert_eq!(editing_history::scope(&ctx), editing_history::Scope::Pattern);
            frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
            assert!(app.patterns[0].lanes == original_pattern.lanes, "pattern undo restores the note");
            assert_eq!(app.chain.as_slice(), &[0]);

            frame(&ctx, &mut app, tap(Key::F8, Modifiers::NONE));
            click_text(&ctx, &mut app, "Starter Patches");
            click_text(&ctx, &mut app, "1 · OTIS × Séance Spectral Byte Feedback");
            let loaded = app.patch_studio_ui.graph;
            assert!(loaded.node_count > 0);
            frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
            assert_eq!(app.patch_studio_ui.graph.node_count, 0, "passes={passes}");
            assert_eq!(app.patterns[0].lanes, original_pattern.lanes);
            assert_eq!(app.chain.as_slice(), &[0]);
            frame(&ctx, &mut app, tap(Key::Y, Modifiers::CTRL));
            assert_eq!(app.patch_studio_ui.graph, loaded);

            frame(&ctx, &mut app, tap(Key::S, Modifiers::COMMAND | Modifiers::SHIFT));
            frame(&ctx, &mut app, vec![Event::Text("scratch-name.json".into())]);
            frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
            assert!(app.project_ui.dialog_open());
            assert_eq!(app.patch_studio_ui.graph, loaded, "text entry keeps native undo");
        }
    }

    #[test]
    fn aligned_control_numeric_edit_coalesces_across_frames_until_blur() {
        for passes in [1, 2] {
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::new(passes).unwrap());
            let mut app = aligned_control_test_app(&ctx);
            let initial = app.patterns[0].clone();
            let position = aligned_control_beats_position(&ctx, &mut app);
            control_pointer(&ctx, &mut app, position, true);
            control_pointer(&ctx, &mut app, position, false);
            assert!(!tracker_focus::owns_keyboard(&ctx), "numeric entry owns keyboard input");
            for (text, expected) in [("2", 2.0), ("3", 23.0), ("4", 234.0)] {
                frame(&ctx, &mut app, vec![Event::Text(text.into())]);
                assert_eq!(app.patterns[0].controls.lanes[0].cells[0].beats, expected);
                assert_eq!(app.histories[0].undo_len(), 1, "typed digits belong to one gesture");
                assert!(!app.control_lanes_ui.open, "closed floating editor cannot end this gesture");
            }
            frame(&ctx, &mut app, tap(Key::Enter, Modifiers::NONE));
            assert!(tracker_focus::owns_keyboard(&ctx));
            assert_eq!(app.histories[0].undo_len(), 1);
            frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
            assert_eq!(app.patterns[0].controls, initial.controls);
            assert_eq!(app.patterns[0].lanes, initial.lanes);
            frame(&ctx, &mut app, tap(Key::Y, Modifiers::CTRL));
            assert_eq!(app.patterns[0].controls.lanes[0].cells[0].beats, 234.0);
        }
    }

    #[test]
    fn aligned_control_drag_returning_to_origin_preserves_redo() {
        for passes in [1, 2] {
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::new(passes).unwrap());
            let mut app = aligned_control_test_app(&ctx);
            app.histories[0].record_before_edit(&app.patterns[0]);
            app.patterns[0].lanes[0][0].active = true;
            app.step_history(0, false);
            let controls = app.patterns[0].controls;
            let position = aligned_control_beats_position(&ctx, &mut app);
            control_pointer(&ctx, &mut app, position, true);
            frame(&ctx, &mut app, vec![Event::PointerMoved(position + egui::vec2(16.0, 0.0))]);
            assert_ne!(app.patterns[0].controls, controls, "the drag must really edit the ramp");
            frame(&ctx, &mut app, Vec::new());
            frame(&ctx, &mut app, vec![Event::PointerMoved(position)]);
            control_pointer(&ctx, &mut app, position, false);
            assert_eq!(app.patterns[0].controls, controls);
            assert_eq!(app.histories[0].undo_len(), 0, "no-op drag adds no undo entry");
            assert_eq!(app.histories[0].redo_len(), 1, "no-op drag retains the note redo");
            frame(&ctx, &mut app, tap(Key::Y, Modifiers::CTRL));
            assert!(app.patterns[0].lanes[0][0].active);
            assert_eq!(app.patterns[0].controls, controls);
        }
    }

    #[test]
    fn switching_control_editors_keeps_separate_undo_transactions() {
        let ctx = egui::Context::default();
        let mut app = aligned_control_test_app(&ctx);
        let initial = app.patterns[0].controls;
        let position = aligned_control_beats_position(&ctx, &mut app);
        control_pointer(&ctx, &mut app, position, true);
        control_pointer(&ctx, &mut app, position, false);
        frame(&ctx, &mut app, vec![Event::Text("2".into())]);
        frame(&ctx, &mut app, vec![Event::Text("3".into())]);
        let aligned = app.patterns[0].controls;
        assert_eq!(aligned.lanes[0].cells[0].beats, 23.0);
        assert_eq!(app.histories[0].undo_len(), 1);
        click_text(&ctx, &mut app, "Controls (1)");
        click_text(&ctx, &mut app, "Triangle");
        let floating = app.patterns[0].controls;
        assert_ne!(floating, aligned);
        assert_eq!(app.histories[0].undo_len(), 2);
        frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
        assert_eq!(app.patterns[0].controls, aligned);
        frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
        assert_eq!(app.patterns[0].controls, initial);
        frame(&ctx, &mut app, tap(Key::Y, Modifiers::CTRL));
        assert_eq!(app.patterns[0].controls, aligned);
        frame(&ctx, &mut app, tap(Key::Y, Modifiers::CTRL));
        assert_eq!(app.patterns[0].controls, floating);
    }

    fn aligned_control_test_app(ctx: &egui::Context) -> LeviathanApp {
        use leviathan_core::control::{ControlCell, ControlOp, ControlTarget};
        let mut app = offline_app(ctx);
        app.patterns[0] = Pattern::default();
        app.deck = Deck::Grid;
        let lane = &mut app.patterns[0].controls.lanes[0];
        lane.enabled = true;
        lane.target = ControlTarget::Visual { parameter: 1 };
        lane.cells[0] = ControlCell { op: ControlOp::Ramp, value: 0.25, beats: 1.0, ..Default::default() };
        app.control_editor.select(0, 0, false);
        for _ in 0..3 { frame(ctx, &mut app, Vec::new()); }
        app
    }

    fn aligned_control_beats_position(ctx: &egui::Context, app: &mut LeviathanApp) -> egui::Pos2 {
        frame(ctx, app, Vec::new()).shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text().ends_with(" beats") =>
                Some(text.visual_bounding_rect().center()),
            _ => None,
        }).expect("the aligned ramp's numeric duration is visible")
    }

    fn control_pointer(ctx: &egui::Context, app: &mut LeviathanApp, position: egui::Pos2, pressed: bool) {
        frame(ctx, app, vec![Event::PointerMoved(position), Event::PointerButton {
            pos: position, button: egui::PointerButton::Primary,
            pressed, modifiers: Modifiers::NONE,
        }]);
    }

    #[test]
    fn control_lane_ui_undo_preserves_notes_and_publishes_restored_patterns() {
        for passes in [1, 2] {
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::new(passes).unwrap());
            let mut app = offline_app(&ctx);
            app.patterns[0] = Pattern::default();
            app.deck = Deck::Grid;
            app.cursor.select(0, 0, SubColumn::Note, false);
            for _ in 0..3 { frame(&ctx, &mut app, Vec::new()); }
            frame(&ctx, &mut app, tap(Key::Q, Modifiers::NONE));
            let notes = app.patterns[0].lanes;
            assert!(notes[0][0].active);
            assert_eq!(app.histories[0].undo_len(), 1);
            frame(&ctx, &mut app, tap(Key::F7, Modifiers::NONE));
            assert_eq!(editing_history::scope(&ctx), editing_history::Scope::Song);
            click_text(&ctx, &mut app, "Controls");
            click_text(&ctx, &mut app, "Unassigned");
            // The control target popup sits above a workspace with the same name.
            click_label(&ctx, &mut app, "Performance", true);
            let assigned = app.patterns[0].controls;
            assert!(assigned.lanes[0].enabled);
            assert_eq!(editing_history::scope(&ctx), editing_history::Scope::Pattern);
            assert_eq!(app.histories[0].undo_len(), 2);
            click_text(&ctx, &mut app, "0 → 1 Ramp");
            let ramp = app.patterns[0].controls;
            assert_ne!(ramp, assigned);
            assert_eq!(app.histories[0].undo_len(), 3);

            app.offline_player = None;
            let (tx, mut rx) = rtrb::RingBuffer::new(32);
            app.audio = AudioControl::new(tx);
            frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
            assert_eq!(app.patterns[0].controls, assigned, "undo only removes the curve");
            assert_eq!(app.patterns[0].lanes, notes);
            let mut restored = 0;
            while let Ok(command) = rx.pop() {
                if let AudioCommand::SetPattern { index, pattern } = command {
                    assert_eq!(index, 0);
                    assert_eq!(pattern.controls, assigned);
                    assert_eq!(pattern.lanes, notes);
                    restored += 1;
                }
            }
            assert_eq!(restored, 1, "one restored pattern reaches the audio command ring");
            frame(&ctx, &mut app, tap(Key::Y, Modifiers::CTRL));
            assert_eq!(app.patterns[0].controls, ramp);
            assert_eq!(app.patterns[0].lanes, notes);
            frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
            frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
            assert!(app.patterns[0].controls.is_empty(), "second undo removes the target assignment");
            assert_eq!(app.patterns[0].lanes, notes, "both control undos preserve the note");
        }
    }

    #[test]
    fn history_follows_real_pattern_edits_from_patch_and_song() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.cursor.select(0, 0, SubColumn::Note, false);
        for _ in 0..3 { frame(&ctx, &mut app, Vec::new()); }
        frame(&ctx, &mut app, tap(Key::F8, Modifiers::NONE));
        click_text(&ctx, &mut app, "Active");
        let patch = app.patch_studio_ui.graph;
        assert_eq!(editing_history::scope(&ctx), editing_history::Scope::Patch);
        let before = app.patterns[0].lanes[0][0];
        click_text(&ctx, &mut app, "Air");
        assert_ne!(app.patterns[0].lanes[0][0], before);
        frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
        assert_eq!(app.patterns[0].lanes[0][0], before);
        assert_eq!(app.patch_studio_ui.graph, patch);

        for owner in [Key::F7, Key::F8] {
            frame(&ctx, &mut app, tap(owner, Modifiers::NONE));
            let lane = app.cursor.lane;
            let row = app.cursor.row;
            let before = app.patterns[0].lanes[lane][row];
            frame(&ctx, &mut app, tap(Key::Q, Modifiers::NONE));
            assert_eq!(editing_history::scope(&ctx), editing_history::Scope::Pattern);
            assert_ne!(app.patterns[0].lanes[lane][row], before);
            frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
            assert_eq!(app.patterns[0].lanes[lane][row], before);
            assert_eq!(app.patch_studio_ui.graph, patch);
        }
    }

    #[test]
    fn history_restores_hybrid_preset_shader_but_leaves_unrelated_scene_edits() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let original = project::CustomShader { name: "existing.wgsl".into(), wgsl: leviathan_gpu::FEEDBACK_SHADER_WGSL.into() };
        app.viewport.restore_custom_shader(Some(original.clone()));
        for _ in 0..3 { frame(&ctx, &mut app, Vec::new()); }
        frame(&ctx, &mut app, tap(Key::F8, Modifiers::NONE));
        click_text(&ctx, &mut app, "Starter Patches");
        click_text(&ctx, &mut app, "6 · Chladni A/V Optical Feedback Loop");
        let graph = app.patch_studio_ui.graph;
        assert!(app.viewport.is_chladni_shader());
        frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
        assert_eq!(app.patch_studio_ui.graph.node_count, 0);
        assert_eq!(app.viewport.custom_shader(), Some(&original));
        frame(&ctx, &mut app, tap(Key::Y, Modifiers::CTRL));
        assert_eq!(app.patch_studio_ui.graph, graph);
        assert!(app.viewport.is_chladni_shader());
        click_text(&ctx, &mut app, "Active");
        assert!(!app.patch_studio_ui.graph.enabled);
        let external = project::CustomShader { name: "scene-edit.wgsl".into(), ..original };
        app.viewport.restore_custom_shader(Some(external.clone()));
        frame(&ctx, &mut app, Vec::new());
        frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
        assert_eq!(app.patch_studio_ui.graph, graph);
        assert_eq!(app.viewport.custom_shader(), Some(&external));
        frame(&ctx, &mut app, tap(Key::Y, Modifiers::CTRL));
        assert!(!app.patch_studio_ui.graph.enabled);
        assert_eq!(app.viewport.custom_shader(), Some(&external));
    }

    #[test]
    fn song_variation_keeps_settings_and_edits_when_relinked() {
        use chain_edit::Edit;
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.deck = Deck::Song;
        let settings = leviathan_core::ChainOverrides {
            repeats: 3, scene: 4, transpose: -3, mute_mask: 2, fill_last: true, ..Default::default()
        };
        app.apply_chain_edit(&ctx, Edit::Insert { at: 0, pattern: 0 });
        app.apply_chain_edit(&ctx, Edit::Overrides(0, settings));
        for _ in 0..3 { frame(&ctx, &mut app, Vec::new()); }
        click_text(&ctx, &mut app, "Duplicate");
        assert_eq!(app.timeline.selected, 1);
        assert_eq!(app.chain.as_slice(), &[0, 0]);
        click_text(&ctx, &mut app, "Make unique");
        assert_eq!(app.chain.as_slice(), &[0, 1]);
        assert_eq!(app.selected_pattern, 1);
        assert_eq!(app.chain.entry_overrides(1), Some(settings));
        assert_eq!(app.patterns[0].lanes, app.patterns[1].lanes);
        let original = app.patterns[0].lanes[0][0].midi;
        app.patterns[1].lanes[0][0].midi = original + 1;
        click_text(&ctx, &mut app, "Undo chain");
        assert_eq!(app.chain.as_slice(), &[0, 0]);
        assert_eq!(app.selected_pattern, 0);
        assert_eq!(app.patterns[0].lanes[0][0].midi, original);
        click_text(&ctx, &mut app, "Redo chain");
        assert_eq!(app.chain.as_slice(), &[0, 1]);
        assert_eq!(app.selected_pattern, 1);
        assert_eq!(app.patterns[1].lanes[0][0].midi, original + 1);
        let restored = project::decode(&project::encode(app.project_snapshot()).unwrap()).unwrap();
        assert_eq!(restored.chain, app.chain);
        assert_eq!(restored.patterns[1].lanes[0][0].midi, original + 1);
        click_text(&ctx, &mut app, "Edit pattern");
        assert_eq!(app.deck, Deck::Grid);
        assert_eq!(editing_history::scope(&ctx), editing_history::Scope::Pattern);
    }

    #[test]
    fn song_variation_copies_the_entry_and_retargets_only_local_phrases() {
        use chain_edit::Edit;
        use leviathan_core::phrase::{Phrase, Slice};
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.apply_arrangement_action(&ctx, ArrangementAction::AddPattern { clone: false });
        app.apply_chain_edit(&ctx, Edit::Insert { at: 0, pattern: 0 });
        app.make_unique(&ctx, 0);
        assert_eq!(app.patterns.len(), 2);
        app.apply_chain_edit(&ctx, Edit::Duplicate(0));
        let slice = Slice { pattern: 0, lane: 0, start: 0, length: 3 };
        let mut phrase = Phrase::new(slice);
        phrase.second = Some(Slice { pattern: 1, ..slice });
        app.patterns[0].controls.lanes[1].phrase = Some(phrase);
        app.set_playing(true);
        app.make_unique(&ctx, 1);
        assert_eq!(app.patterns.len(), 2);
        app.set_playing(false);
        app.make_unique(&ctx, 1);
        let copy = app.patterns[2].controls.lanes[1].phrase.unwrap();
        assert_eq!(copy.first.pattern, 2);
        assert_eq!(copy.second, phrase.second);
        assert_eq!(app.patterns[0].controls.lanes[1].phrase, Some(phrase));
        app.apply_chain_edit(&ctx, Edit::Relink { at: 1, pattern: 255 });
        assert_eq!(app.chain.as_slice(), &[0, 2]);
        app.apply_chain_edit(&ctx, Edit::Relink { at: 1, pattern: 0 });
        assert_eq!(app.chain.as_slice(), &[0, 0]);
        while app.patterns.len() < project::PATTERN_BANK_CAPACITY {
            project::push_blank_pattern(&mut app.patterns);
        }
        app.make_unique(&ctx, 1);
        assert_eq!(app.patterns.len(), project::PATTERN_BANK_CAPACITY);
        assert_eq!(app.chain.as_slice(), &[0, 0]);
    }

    #[test]
    fn song_timeline_auditions_without_rewriting_the_chain() {
        use chain_edit::Edit;
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.apply_chain_edit(&ctx, Edit::Insert { at: 0, pattern: 0 });
        app.apply_chain_edit(&ctx, Edit::Duplicate(0));
        let original = app.chain;
        app.deck = Deck::Song;
        app.timeline.selected = 1;
        for _ in 0..3 { frame(&ctx, &mut app, Vec::new()); }
        click_text(&ctx, &mut app, "Loop");
        assert!(app.playing);
        assert_eq!(app.latest_song.chain_entry, Some(1));
        assert_eq!(app.latest_song.section, Some((1, 1)));
        click_text(&ctx, &mut app, "Release loop 2–2");
        assert!(app.playing);
        assert_eq!(app.latest_song.section, None);
        assert_eq!(app.chain, original);
        app.set_playing(false);
        click_text(&ctx, &mut app, "Duplicate");
        assert_eq!(app.chain.as_slice().len(), 3);
        click_text(&ctx, &mut app, "Undo chain");
        assert_eq!(app.chain, original);
    }

    #[test]
    fn history_chain_entry_menu_moves_duplicates_and_keeps_shortcuts_inside_menu() {
        use chain_edit::Edit;
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.apply_arrangement_action(&ctx, ArrangementAction::AddPattern { clone: true });
        app.apply_chain_edit(&ctx, Edit::Insert { at: 0, pattern: 0 });
        app.apply_chain_edit(&ctx, Edit::Insert { at: 1, pattern: 1 });
        app.apply_chain_edit(&ctx, Edit::Overrides(0, leviathan_core::ChainOverrides { mute_mask: 5, transpose: 7, ..Default::default() }));
        let original = app.chain;
        app.deck = Deck::Song;
        for _ in 0..3 { frame(&ctx, &mut app, Vec::new()); }
        click_text(&ctx, &mut app, "+7 st · 2 muted");
        assert!(session_ui::song_menu_open(&ctx));
        for (key, modifiers) in [(Key::F3, Modifiers::NONE), (Key::Space, Modifiers::NONE), (Key::Z, Modifiers::COMMAND)] {
            frame(&ctx, &mut app, tap(key, modifiers));
            assert_eq!(app.chain, original);
            assert_eq!(app.deck, Deck::Song);
            assert!(!app.playing);
        }
        click_text(&ctx, &mut app, "Move down");
        assert_eq!(app.chain.as_slice(), &[1, 0]);
        assert_eq!(app.chain.entry_overrides(1), original.entry_overrides(0));
        click_text(&ctx, &mut app, "Undo chain");
        assert_eq!(app.chain, original);
        click_text(&ctx, &mut app, "+7 st · 2 muted");
        click_text(&ctx, &mut app, "Duplicate entry");
        assert_eq!(app.chain.as_slice(), &[0, 0, 1]);
        assert_eq!(app.chain.entry_overrides(1), original.entry_overrides(0));
    }

    #[test]
    fn chain_history_rejects_running_edits_and_recues_paused_structure() {
        use chain_edit::Edit;
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.apply_arrangement_action(&ctx, ArrangementAction::AddPattern { clone: true });
        app.apply_chain_edit(&ctx, Edit::Insert { at: 0, pattern: 0 });
        app.apply_chain_edit(&ctx, Edit::Insert { at: 1, pattern: 1 });
        app.apply_chain_edit(&ctx, Edit::Overrides(1, leviathan_core::ChainOverrides { mute_mask: 5, transpose: -7, ..Default::default() }));
        let before = app.chain;
        app.set_playing(true);
        let transport = app.latest_song;
        app.apply_chain_edit(&ctx, Edit::Move { from: 0, to: 1 });
        app.step_chain_history(editing_history::Action::Undo);
        assert_eq!(app.chain, before);
        assert_eq!(app.latest_song, transport);
        app.set_playing(false);
        app.apply_chain_edit(&ctx, Edit::Move { from: 1, to: 0 });
        assert_eq!(app.chain.as_slice(), &[1, 0]);
        assert_eq!(app.chain.entry_overrides(0), before.entry_overrides(1));
        assert_eq!(app.latest_song.chain_entry, Some(0));
        assert_eq!(app.latest_song.pattern, 1);
        assert_eq!(app.transport_position.1, 0);
        assert!(!app.playing);
        app.step_chain_history(editing_history::Action::Undo);
        assert_eq!(app.chain, before);
        assert_eq!(app.latest_song.pattern, 0);
        app.step_chain_history(editing_history::Action::Redo);
        assert_eq!(app.latest_song.pattern, 1);
        let saved = app.project_snapshot();
        app.install_project(saved);
        assert!(app.chain_history.undo_label().is_none(), "a loaded project starts a new history");
        app.offline_player = None;
        app.set_playing(true);
        app.set_playing(false);
        assert!(!app.playing && !app.chain_editable(), "the pause must be acknowledged first");
        let waiting = app.chain;
        app.apply_chain_edit(&ctx, Edit::Clear);
        assert_eq!(app.chain, waiting);
        app.applied_play_request = app.play_request;
        assert!(app.chain_editable());
    }

    #[test]
    fn tracker_navigation_survives_startup_and_immediate_focus_acquisition() {
        for passes in [1, 2] {
            for clicked in [false, true] {
                let ctx = egui::Context::default();
                ctx.options_mut(|options| {
                    options.max_passes = std::num::NonZeroUsize::new(passes).unwrap();
                });
                let mut app = offline_app(&ctx);
                app.deck = Deck::Grid;
                app.patterns[0] = Pattern { length: 32, ..Pattern::default() };
                app.patterns[0].lanes[0][0] = NoteCell {
                    active: true, midi: 60, ..NoteCell::default()
                };
                frame(&ctx, &mut app, Vec::new());
                frame(&ctx, &mut app, Vec::new());
                if clicked {
                    // Start in a real numeric TextEdit, then click the tracker.
                    // The next input is Tab: no idle frame may be needed to lock focus.
                    click_text(&ctx, &mut app, "132.0");
                    assert!(!tracker_focus::owns_keyboard(&ctx));
                    click_text(&ctx, &mut app, "C-4 ");
                    assert!(tracker_focus::owns_keyboard(&ctx));
                }
                let first_lane = app.cursor.lane;
                let undo_before = app.histories[0].undo_len();
                frame(&ctx, &mut app, tap(Key::Tab, Modifiers::NONE));
                let next_lane = (first_lane + 1) % NUM_LANES;
                assert_eq!(app.cursor.lane, next_lane, "passes={passes}, clicked={clicked}");
                frame(&ctx, &mut app, tap(Key::Q, Modifiers::NONE));
                assert_eq!(app.patterns[0].lanes[next_lane][0].midi, 72);
                assert!(app.patterns[0].lanes[next_lane][0].active);
                assert_eq!(app.cursor.row, 1, "one note advances exactly one row");
                assert_eq!(app.histories[0].undo_len(), undo_before + 1, "input is delivered once across passes");
                frame(&ctx, &mut app, tap(Key::Tab, Modifiers::SHIFT));
                assert_eq!(app.cursor.lane, first_lane);
                frame(&ctx, &mut app, tap(Key::ArrowDown, Modifiers::NONE));
                assert_eq!(app.cursor.row, 2);
                frame(&ctx, &mut app, tap(Key::ArrowUp, Modifiers::SHIFT));
                assert_eq!(app.cursor.active_rect().dimensions(), (1, 2));
                frame(&ctx, &mut app, tap(Key::Escape, Modifiers::NONE));
                assert!(app.cursor.anchor.is_none());
                assert!(tracker_focus::owns_keyboard(&ctx));

                frame(&ctx, &mut app, tap(Key::F3, Modifiers::NONE));
                assert_eq!(app.deck, Deck::Mixer);
                frame(&ctx, &mut app, tap(Key::F8, Modifiers::NONE));
                assert_eq!(app.patch_studio_ui.layout, patch_studio_ui::PatchLayoutMode::RightSplit);
                frame(&ctx, &mut app, tap(Key::Space, Modifiers::NONE));
                assert!(app.playing);

                app.follow_playback = true;
                app.applied_play_request = app.play_request;
                app.cursor.moved_this_frame = false;
                app.latest_song.pattern = 0;
                app.transport_position.1 = 4;
                assert_eq!(app.follow_row(&ctx, false), Some(4), "tracker focus must not disable Follow");
            }
        }
    }

    #[test]
    fn project_text_input_and_tab_do_not_edit_the_tracker() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.deck = Deck::Grid;
        frame(&ctx, &mut app, Vec::new());
        frame(&ctx, &mut app, tap(Key::S, Modifiers::COMMAND | Modifiers::SHIFT));
        assert!(app.project_ui.dialog_open());
        assert!(!tracker_focus::owns_keyboard(&ctx));
        let before = app.patterns[0].lanes;
        let cursor = (app.cursor.lane, app.cursor.row);
        frame(&ctx, &mut app, tap(Key::A, Modifiers::COMMAND));
        frame(&ctx, &mut app, vec![Event::Text("typed-project.leviathan.json".into())]);
        let text_focus = ctx.memory(|memory| memory.focused());
        frame(&ctx, &mut app, tap(Key::Tab, Modifiers::NONE));
        assert_ne!(ctx.memory(|memory| memory.focused()), text_focus, "dialog retains normal Tab traversal");
        for key in [Key::Q, Key::F3, Key::F8] {
            frame(&ctx, &mut app, tap(key, Modifiers::NONE));
        }
        assert_eq!(app.patterns[0].lanes, before);
        assert_eq!((app.cursor.lane, app.cursor.row), cursor);
        assert_eq!(app.deck, Deck::Grid);
        assert_eq!(app.patch_studio_ui.layout, patch_studio_ui::PatchLayoutMode::Off);
    }

    #[test]
    fn context_drawer_preserves_tracker_columns_with_split_and_narrow_windows() {
        for (size, split) in [
            (egui::vec2(1280.0, 840.0), true),
            (egui::vec2(1024.0, 768.0), true),
            (egui::vec2(800.0, 600.0), false),
        ] {
            for (deck, inspector_label) in [(Deck::Voice, "Step Lock"), (Deck::Mixer, "Lane Mixer")] {
                let ctx = egui::Context::default();
                let mut app = offline_app(&ctx);
                app.deck = deck;
                if split {
                    app.patch_studio_ui.layout = patch_studio_ui::PatchLayoutMode::RightSplit;
                }
                for _ in 0..3 {
                    frame_at(&ctx, &mut app, size, Vec::new());
                }
                let output = frame_at(&ctx, &mut app, size, Vec::new());
                let visible_text = |label: &str| {
                    output.shapes.iter().find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            let rect = text.visual_bounding_rect();
                            assert!(shape.clip_rect.contains_rect(rect), "{label} clipped at {size:?}, {deck:?}");
                            Some(rect)
                        }
                        _ => None,
                    }).unwrap_or_else(|| panic!("Missing {label} at {size:?}, {deck:?}"))
                };
                let first = visible_text(&format!("1 {}", app.lane_patches[0].machine.short_name()));
                let last = visible_text(&format!("{NUM_LANES} {}", app.lane_patches[NUM_LANES - 1].machine.short_name()));
                let inspector = visible_text(inspector_label);
                assert!(first.right() < last.left());
                assert!((first.top() - last.top()).abs() < 1.0);
                assert!(inspector.top() > last.bottom() + 80.0, "Inspector must be below the tracker");
            }
        }
    }

    #[test]
    fn dragging_patch_nodes_saves_positions_without_sending_audio_graph_commands() {
        use leviathan_dsp::patchbay::{PatchGraph, PatchModule, SeanceSlotConfig};
        use leviathan_dsp::seance::FftSize;
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let (tx, mut rx) = rtrb::RingBuffer::new(16);
        app.audio = AudioControl::new(tx);
        app.offline_player = None;
        app.deck = Deck::Grid;
        let mut graph = PatchGraph { node_count: 1, ..PatchGraph::default() };
        graph.nodes[0].id = 1;
        graph.nodes[0].pos = [260.0, 100.0];
        graph.nodes[0].module = PatchModule::Seance {
            size: FftSize::S2048, seed: 0, mix: 1.0,
            release_ms: leviathan_dsp::patchbay::SEANCE_RELEASE_MS,
            slots: [SeanceSlotConfig::Off; 4],
        };
        assert!(graph.compile());
        app.patch_studio_ui.graph = graph;
        app.patch_studio_ui.layout = patch_studio_ui::PatchLayoutMode::RightSplit;
        app.instruments.patch_studio = app.patch_studio_ui.snapshot();
        let mut output = frame(&ctx, &mut app, Vec::new());
        for _ in 0..3 { output = frame(&ctx, &mut app, Vec::new()); }
        while rx.pop().is_ok() {}
        let header = output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "SEANCE #1" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        }).expect("visible module header");
        let pointer = |pos, pressed| Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        };
        frame(&ctx, &mut app, vec![Event::PointerMoved(header), pointer(header, true)]);
        let moved = header + egui::vec2(36.0, 12.0);
        frame(&ctx, &mut app, vec![Event::PointerMoved(moved)]);
        frame(&ctx, &mut app, vec![pointer(moved, false)]);
        assert_ne!(app.patch_studio_ui.graph.nodes[0].pos, graph.nodes[0].pos);
        assert_eq!(app.patch_studio_ui.graph.nodes[0].module, graph.nodes[0].module);
        assert_eq!(app.instruments.patch_studio, app.patch_studio_ui.snapshot());
        while let Ok(command) = rx.pop() {
            assert!(!matches!(command, AudioCommand::SetPatchGraph(_)), "layout drag reached the audio graph");
        }
        let saved = project::decode(&project::encode(app.project_snapshot()).unwrap()).unwrap();
        assert_eq!(saved.instruments.patch_studio.nodes[0].pos, app.patch_studio_ui.graph.nodes[0].pos);
        let moved_position = app.patch_studio_ui.graph.nodes[0].pos;
        for (key, modifiers, expected) in [
            (Key::Z, Modifiers::COMMAND, graph.nodes[0].pos),
            (Key::Y, Modifiers::CTRL, moved_position),
        ] {
            frame(&ctx, &mut app, tap(key, modifiers));
            assert_eq!(app.patch_studio_ui.graph.nodes[0].pos, expected);
            assert_eq!(app.instruments.patch_studio, app.patch_studio_ui.snapshot());
            while let Ok(command) = rx.pop() {
                assert!(!matches!(command, AudioCommand::SetPatchGraph(_)), "layout undo/redo reached the audio graph");
            }
        }

        // A real graph edit still follows the ordinary command path.
        click_text(&ctx, &mut app, "Active");
        let installed = std::iter::from_fn(|| rx.pop().ok()).filter_map(|command| match command {
            AudioCommand::SetPatchGraph(graph) => Some(graph),
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(installed.len(), 1);
        assert!(!installed[0].enabled);
        assert_eq!(installed[0].nodes[0].pos, app.patch_studio_ui.graph.nodes[0].pos);
    }

    fn click_text(ctx: &egui::Context, app: &mut LeviathanApp, label: &str) {
        click_label(ctx, app, label, false);
    }

    fn click_label(ctx: &egui::Context, app: &mut LeviathanApp, label: &str, frontmost: bool) {
        let output = frame(ctx, app, Vec::new());
        let mut matches = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            });
        let position = if frontmost { matches.next_back() } else { matches.next() }
            .unwrap_or_else(|| panic!("Visible control {label:?}"));
        let pointer = |pressed| Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(ctx, app, vec![Event::PointerMoved(position), pointer(true)]);
        frame(ctx, app, vec![pointer(false)]);
    }

    #[test]
    fn audio_status_details_open_on_click_without_hover() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        click_text(&ctx, &mut app, "Audio unavailable");
        let output = frame(&ctx, &mut app, Vec::new());
        // Menus have separate state from Memory::popup in egui 0.31. Check
        // their visible contents, including text that exists only in this menu.
        for label in ["Offline test clock", "The transport display can run without an audio output."] {
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == label
                    && shape.clip_rect.contains_rect(text.visual_bounding_rect()))), "Missing {label}");
        }
    }

    #[test]
    fn transport_space_does_not_activate_a_focused_transpose_button() {
        for passes in [1, 2] {
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::new(passes).unwrap());
            let mut app = offline_app(&ctx);
            app.deck = Deck::Grid;
            app.patterns[0] = Pattern::default();
            app.patterns[0].lanes[0][0] = NoteCell { active: true, midi: 60, ..NoteCell::default() };
            app.cursor.select(0, 0, SubColumn::Note, false);
            click_text(&ctx, &mut app, "+1");
            assert_eq!(app.patterns[0].lanes[0][0].midi, 61);
            let transpose = ctx.interaction_snapshot(|interaction| interaction.clicked)
                .expect("the real transpose button was clicked");
            ctx.memory_mut(|memory| memory.request_focus(transpose));
            frame(&ctx, &mut app, Vec::new());
            assert!(ctx.memory(|memory| memory.has_focus(transpose)));
            let notes = app.patterns[0].lanes;
            let undo = app.histories[0].undo_len();

            for (modifiers, playing) in [
                (Modifiers::NONE, true),
                (Modifiers::NONE, false),
                (Modifiers::SHIFT, true),
                (Modifiers::NONE, false),
            ] {
                frame(&ctx, &mut app, tap(Key::Space, modifiers));
                assert_eq!(app.playing, playing, "passes={passes}, modifiers={modifiers:?}");
                assert_eq!(app.patterns[0].lanes, notes, "Space must not transpose notes");
                assert_eq!(app.histories[0].undo_len(), undo);
            }

            click_text(&ctx, &mut app, "132.0");
            let text = ctx.memory(|memory| memory.focused()).expect("BPM text edit has focus");
            assert!(egui::TextEdit::load_state(&ctx, text).is_some());
            for modifiers in [Modifiers::NONE, Modifiers::SHIFT] {
                frame(&ctx, &mut app, tap(Key::Space, modifiers));
                assert!(!app.playing, "numeric text entry keeps Space");
                assert_eq!(app.patterns[0].lanes, notes);
            }
        }
    }

    #[test]
    fn open_toolbar_menus_block_workspace_and_transport_shortcuts() {
        use patch_studio_ui::PatchLayoutMode;
        for label in ["File", "MIDI", "Audio unavailable", "SoundLink", "Patchbay"] {
            let ctx = egui::Context::default();
            let mut app = offline_app(&ctx);
            click_text(&ctx, &mut app, label);
            for (shortcut, modifiers) in [
                (Key::F8, Modifiers::NONE),
                (Key::F8, Modifiers::SHIFT),
                (Key::Space, Modifiers::NONE),
                (Key::Space, Modifiers::SHIFT),
                (Key::F3, Modifiers::NONE),
            ] {
                frame(&ctx, &mut app, tap(shortcut, modifiers));
                assert_eq!(app.patch_studio_ui.layout, PatchLayoutMode::Off, "{label}");
                assert_eq!(app.deck, Deck::Voice, "{label}");
                assert!(!app.playing, "{label} allowed {shortcut:?}");
            }
            frame(&ctx, &mut app, tap(Key::Escape, Modifiers::NONE));
            frame(&ctx, &mut app, tap(Key::F8, Modifiers::NONE));
            assert_eq!(app.patch_studio_ui.layout, PatchLayoutMode::RightSplit, "{label}");
            frame(&ctx, &mut app, tap(Key::Space, Modifiers::NONE));
            assert!(app.playing, "Transport should resume accepting keys after {label} closes");
        }
    }

    #[test]
    fn soundlink_menu_stays_visible_when_transport_status_changes() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.offline_player = None;
        click_text(&ctx, &mut app, "SoundLink");
        for (chain, queued) in [
            (Some(0), None),
            (Some(0), Some(LaunchTarget::Pattern(0))),
            (None, Some(LaunchTarget::Chain)),
            (None, None),
        ] {
            app.latest_song.chain_entry = chain;
            app.latest_song.queued = queued;
            let output = frame(&ctx, &mut app, tap(Key::F8, Modifiers::NONE));
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == "LINK"
                    && shape.clip_rect.contains_rect(text.visual_bounding_rect()))),
                "SoundLink disappeared for chain={chain:?}, queued={queued:?}");
            assert_eq!(app.patch_studio_ui.layout, patch_studio_ui::PatchLayoutMode::Off);
        }
        frame(&ctx, &mut app, tap(Key::Escape, Modifiers::NONE));
        frame(&ctx, &mut app, tap(Key::F8, Modifiers::NONE));
        assert_eq!(app.patch_studio_ui.layout, patch_studio_ui::PatchLayoutMode::RightSplit);
    }

    #[test]
    fn tablet_scrub_uses_one_undo_and_sends_real_cell_commands() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let (tx, mut rx) = rtrb::RingBuffer::new(16);
        app.audio = AudioControl::new(tx);
        app.offline_player = None;
        let original = app.patterns[0].lanes[0][0];
        assert!(original.active);
        let mut gesture = tablet_ui::ScrubDrag::new(tablet_ui::ScrubMode::Note, original);
        app.apply_tablet_scrub(0, 0, 0, &mut gesture, 0.0);
        assert_eq!(app.histories[0].undo_len(), 0);
        assert!(rx.pop().is_err());
        app.apply_tablet_scrub(0, 0, 0, &mut gesture, 8.0);
        app.apply_tablet_scrub(0, 0, 0, &mut gesture, 24.0);
        assert_eq!(app.patterns[0].lanes[0][0].midi, original.midi + 3);
        for semitones in [1, 3] {
            assert!(matches!(rx.pop(), Ok(AudioCommand::SetCell {
                pattern: 0, lane: 0, row: 0, cell,
            }) if cell.midi == original.midi + semitones));
        }
        assert_eq!(app.histories[0].undo_len(), 1);
        app.step_history(0, false);
        assert_eq!(app.patterns[0].lanes[0][0], original);
    }

    #[test]
    fn portrait_keeps_eight_lanes_and_the_note_keyboard_in_view() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.deck = Deck::Grid;
        app.exercise_tablet_layout = true;
        app.simulated_system_bars = Some(system_bars::Edges {
            top: 36,
            bottom: 56,
            left: 8,
            right: 8,
        });
        let size = egui::vec2(600.0, 900.0);

        fn bounds(output: &egui::FullOutput, label: &str) -> egui::Rect {
            output.shapes.iter().find_map(|shape| {
                if let egui::Shape::Text(text) = &shape.shape {
                    if text.galley.text() == label {
                        let rect = text.visual_bounding_rect();
                        assert!(shape.clip_rect.contains_rect(rect), "{label} is clipped");
                        return Some(rect);
                    }
                }
                None
            }).unwrap_or_else(|| panic!("Missing {label}"))
        }

        let output = frame_at(&ctx, &mut app, size, Vec::new());
        let last_lane = format!("{NUM_LANES} {}", app.lane_patches[NUM_LANES - 1].machine.short_name());
        let first_lane = format!("1 {}", app.lane_patches[0].machine.short_name());
        let first = bounds(&output, &first_lane);
        let last = bounds(&output, &last_lane);
        assert!(first.max.x < last.min.x && last.max.x < size.x);
        let c = bounds(&output, "C");
        let b = bounds(&output, "B");
        assert!(last.max.y < c.min.y && c.max.y < b.min.y && b.max.y < size.y);
        let play = bounds(&output, "Play");
        assert!(play.min.y >= 36.0 && play.max.y < first.min.y);
        assert!(first.min.x >= 8.0 && last.max.x <= size.x - 8.0);
        assert!(b.max.y <= size.y - 56.0);

        // If Android hides navigation, reclaim the bottom rather than using a fixed pad.
        app.simulated_system_bars.as_mut().unwrap().bottom = 0;
        let no_nav = frame_at(&ctx, &mut app, size, Vec::new());
        assert!(bounds(&no_nav, "B").min.y >= b.min.y + 55.0);
        app.simulated_system_bars.as_mut().unwrap().bottom = 56;

        // With an inspector open, the grid and keyboard still share the screen.
        app.deck = Deck::Mixer;
        let output = frame_at(&ctx, &mut app, size, Vec::new());
        assert!(bounds(&output, &last_lane).max.y < bounds(&output, "C").min.y);
    }

    #[test]
    fn landscape_thumb_rails_stay_inside_the_safe_area() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.deck = Deck::Grid;
        app.exercise_tablet_layout = true;
        app.simulated_system_bars = Some(system_bars::Edges {
            left: 18, right: 28, top: 28, bottom: 38,
        });
        let output = frame_at(&ctx, &mut app, egui::vec2(1120.0, 625.0), Vec::new());
        for (label, left_side) in [("From row", true), ("Oct +", false)] {
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == label
                    && shape.clip_rect.contains_rect(text.visual_bounding_rect())
                    && ((text.pos.x < 560.0) == left_side)
                    && text.pos.y > 490.0
                    && text.visual_bounding_rect().bottom() <= 587.0
            )), "Landscape rail control not visible: {label}");
        }
    }

    #[test]
    fn visual_sampler_actions_fit_in_the_portrait_safe_area() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.exercise_tablet_layout = true;
        app.deck = Deck::Samples;
        app.visual_sampler = visual_sampler::VisualSampler::four_hit_fixture();
        app.simulated_system_bars = Some(system_bars::Edges {
            top: 36, bottom: 56, ..Default::default()
        });
        let output = frame_at(&ctx, &mut app, egui::vec2(600.0, 900.0), Vec::new());
        for label in ["Waveform editor", "Play trim", "Play 4", "Split to Kit", "Enter hit"] {
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == label
                    && shape.clip_rect.contains_rect(text.visual_bounding_rect())
            )), "Control not visible: {label}");
        }
    }

    #[test]
    fn visual_sampler_four_hits_round_trip_and_undo_without_the_source() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.visual_sampler = visual_sampler::VisualSampler::four_hit_fixture();
        app.patterns[0] = Pattern::default();
        let lane = 2;
        app.lane_patches[lane] = LanePatch::for_machine(MachineKind::OtisKit);
        app.lane_patches[lane].params[0] = 0.875;
        app.cursor.select(lane, 0, SubColumn::Note, false);
        app.commit_visual_split(2).unwrap();
        assert!(app.commit_visual_split(2).is_err());
        for slot in 2..6 {
            app.enter_visual_hit(slot).unwrap();
        }
        let bytes = project::encode(app.project_snapshot()).unwrap();
        drop(std::mem::take(&mut app.visual_sampler));
        let from_disk = project::decode(&bytes).unwrap();
        for (row, slot) in (2..6).enumerate() {
            let sample = from_disk.instruments.kit.samples[slot].as_ref().unwrap();
            assert_eq!(sample.pcm.len(), 4);
            assert_eq!(sample.rate, 48_000);
            assert_eq!(from_disk.patterns[0].lanes[lane][row].midi, [67, 60, 61, 62][row]);
            assert!(from_disk.patterns[0].lanes[lane][row].active);
        }
        app.visual_sampler = visual_sampler::VisualSampler::default();
        app.undo_visual_split().unwrap();
        assert!(app.instruments.kit.samples.iter().all(Option::is_none));
    }

    #[test]
    fn touch_note_writes_before_preview_and_wraps_at_pattern_end() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let (tx, mut rx) = rtrb::RingBuffer::new(8);
        app.audio = AudioControl::new(tx);
        app.offline_player = None;
        app.patterns[0].length = 12;
        app.cursor.select(2, 12, SubColumn::Note, false);
        app.enter_touch_note(0, 72);
        assert!(rx.pop().is_err(), "inactive rows don't accept touch notes");

        app.cursor.select(2, 11, SubColumn::Note, false);
        app.enter_touch_note(0, 72);
        let edited = app.patterns[0].lanes[2][11];
        assert_eq!(app.cursor.row, 0);
        assert!(edited.active);
        assert!(!edited.air);
        assert_eq!(edited.midi, 72);
        assert!(matches!(rx.pop(), Ok(AudioCommand::SetCell {
            pattern: 0, lane: 2, row: 11, cell,
        }) if cell == edited));
        assert!(matches!(rx.pop(), Ok(AudioCommand::PreviewStep {lane: 2, cell}) if cell == edited));
    }

    #[test]
    fn desktop_note_entry_previews_once_and_other_edits_stay_silent() {
        for passes in [1, 2] {
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::new(passes).unwrap());
            let mut app = offline_app(&ctx);
            let (tx, mut rx) = rtrb::RingBuffer::new(64);
            app.audio = AudioControl::new(tx);
            app.offline_player = None;
            app.deck = Deck::Grid;
            app.patterns[0] = Pattern::default();
            app.cursor.select(2, 3, SubColumn::Note, false);
            frame(&ctx, &mut app, Vec::new());
            while rx.pop().is_ok() {}

            frame(&ctx, &mut app, tap(Key::Q, Modifiers::NONE));
            let cell = app.patterns[0].lanes[2][3];
            assert_eq!(cell.midi, 72);
            assert_eq!(app.cursor.row, 4);
            let commands: Vec<_> = std::iter::from_fn(|| rx.pop().ok()).collect();
            let writes: Vec<_> = commands.iter().enumerate().filter(|(_, command)| matches!(command,
                AudioCommand::SetCell { pattern: 0, lane: 2, row: 3, cell: edited } if *edited == cell)).collect();
            let previews: Vec<_> = commands.iter().enumerate().filter(|(_, command)| matches!(command,
                AudioCommand::PreviewStep { lane: 2, cell: heard } if *heard == cell)).collect();
            assert_eq!(writes.len(), 1);
            assert_eq!(previews.len(), 1);
            assert!(writes[0].0 < previews[0].0, "the edited lock/note is sent before audition");

            for (column, key, modifiers) in [
                (SubColumn::Note, Key::Delete, Modifiers::NONE),
                (SubColumn::Note, Key::Delete, Modifiers::SHIFT),
                (SubColumn::Note, Key::Backspace, Modifiers::NONE),
                (SubColumn::Note, Key::Backtick, Modifiers::NONE),
                (SubColumn::Note, Key::Enter, Modifiers::NONE),
                (SubColumn::Velocity, Key::Num6, Modifiers::NONE),
                (SubColumn::Note, Key::ArrowUp, Modifiers::CTRL),
            ] {
                app.cursor.select(2, 3, column, false);
                frame(&ctx, &mut app, tap(key, modifiers));
                assert!(!std::iter::from_fn(|| rx.pop().ok()).any(|command|
                    matches!(command, AudioCommand::PreviewStep { .. })), "{key:?} must not audition");
            }
            let text = app.cursor.copy_selection(&app.patterns[0]).unwrap();
            frame(&ctx, &mut app, vec![Event::Paste(text)]);
            assert!(!std::iter::from_fn(|| rx.pop().ok()).any(|command|
                matches!(command, AudioCommand::PreviewStep { .. })));

            click_text(&ctx, &mut app, "Preview edits");
            assert!(!app.preview_edits);
            tracker_focus::acquire(&ctx);
            frame(&ctx, &mut app, tap(Key::Q, Modifiers::NONE));
            assert!(!std::iter::from_fn(|| rx.pop().ok()).any(|command|
                matches!(command, AudioCommand::PreviewStep { .. })));
            app.preview_edits = true;
            app.playing = true;
            frame(&ctx, &mut app, tap(Key::W, Modifiers::NONE));
            assert!(!std::iter::from_fn(|| rx.pop().ok()).any(|command|
                matches!(command, AudioCommand::PreviewStep { .. })), "running entry must not double trigger");
        }
    }

    #[test]
    fn selected_step_audition_does_not_edit_or_move_the_cursor() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let (tx, mut rx) = rtrb::RingBuffer::new(64);
        app.audio = AudioControl::new(tx);
        app.offline_player = None;
        app.preview_edits = false;
        app.cursor.select(2, 3, SubColumn::Note, false);
        let cell = NoteCell { active: true, midi: 72, velocity: 91, ..NoteCell::default() };
        app.patterns[0].lanes[2][3] = cell;
        frame(&ctx, &mut app, Vec::new());
        while rx.pop().is_ok() {}
        let before = app.patterns[0].clone();
        let undo = app.histories[0].undo_len();
        click_text(&ctx, &mut app, "Audition step");
        let commands: Vec<_> = std::iter::from_fn(|| rx.pop().ok()).collect();
        assert_eq!(commands.iter().filter(|command| matches!(command,
            AudioCommand::PreviewStep { lane: 2, cell: heard } if *heard == cell)).count(), 1);
        assert!(!commands.iter().any(|command| matches!(command, AudioCommand::SetCell { .. } | AudioCommand::SetPattern { .. })));
        assert_eq!(app.patterns[0].lanes, before.lanes);
        assert_eq!((app.cursor.lane, app.cursor.row), (2, 3));
        assert_eq!(app.histories[0].undo_len(), undo);
        app.playing = true;
        assert!(!app.can_audition_step());
        app.playing = false;
        app.patterns[0].lanes[2][3].air = true;
        assert!(!app.can_audition_step());
    }

    #[test]
    fn failed_capture_keeps_stereo_take_and_kit_destination_unchanged() {
        for destination in [None, Some(2)] {
            for changed in [capture::Timing::new(48_000, 60.0), None, capture::Timing::new(96_000, 120.0)] {
                let ctx = egui::Context::default();
                let mut app = offline_app(&ctx);
                let old_take = Take::new(48_000, vec![[2000, -6000]; 2]).unwrap();
                let old_slot = kit::KitSample::new("Keep".into(), 48_000, vec![100, 200]).unwrap();
                app.instruments.take = Some(old_take.clone());
                app.instruments.kit.samples[2] = Some(old_slot.clone());
                app.capture_kit_slot = destination;
                let (port, mut recorder) = Recorder::channel();
                app.capture_port = port;
                let timing = capture::Timing::new(48_000, 120.0);
                assert!(app.capture_port.request(app.project_generation, leviathan_dsp::CaptureTap::Bend, 8, timing));
                recorder.arm(app.project_generation);
                assert!(recorder.tap(0.0, None, true, timing).is_some());
                recorder.push([0.5, 0.25]);
                assert!(recorder.tap(0.25, None, true, changed).is_none());
                frame(&ctx, &mut app, Vec::new());
                assert!(!app.capture_port.busy());
                assert!(app.rack_panel.status.contains("previous target kept"));
                assert!(Arc::ptr_eq(app.instruments.take.as_ref().unwrap(), &old_take));
                assert!(Arc::ptr_eq(app.instruments.kit.samples[2].as_ref().unwrap(), &old_slot));
            }
        }
    }

    #[test]
    fn momentary_fill_reaches_the_existing_evaluator_and_releases() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let mut fill = tablet_ui::TouchFill::default();
        app.set_fill(fill.update(false, true));
        assert!(app.offline_player.as_ref().unwrap().evaluator.fill_active);
        app.set_fill(fill.update(false, false));
        assert!(!app.offline_player.as_ref().unwrap().evaluator.fill_active);
    }

    #[test]
    fn step_lock_exposes_timbre_controls_for_the_effective_machine() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.cursor.select(0, 0, SubColumn::Note, false);
        assert_eq!(app.lane_patches[0].machine, MachineKind::KickDrum);
        frame(&ctx, &mut app, tap(Key::F2, Modifiers::NONE));
        let visible = |output: &egui::FullOutput, label| {
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
            })
        };
        for (machine, project_label, lane_label) in [
            (
                MachineKind::ByteBusR2r,
                "BBUS cycle lock · Project",
                Some("BBUS grit · Lane 1"),
            ),
            (
                MachineKind::OtisTranswave,
                "OTIS warm tables · Project",
                None,
            ),
            (
                MachineKind::Fs77FormantFm,
                "Oversample FS77, legacy FM4 and Acid · Project",
                Some("FM and Acid grit · Lane 1"),
            ),
        ] {
            app.patterns[0].lanes[0][0].lock.machine = machine as i16;
            let output = frame(&ctx, &mut app, Vec::new());
            assert!(visible(&output, project_label), "{machine:?}");
            if let Some(label) = lane_label {
                assert!(visible(&output, label), "{machine:?}");
            }
        }
        click_text(&ctx, &mut app, "FM and Acid grit · Lane 1");
        assert_eq!(app.instruments.oversample.grit_lanes(), 1);

        // Native FM4 owns its reconstruction; the old oversampling
        // controls apply only to an explicitly selected legacy FM4 lane.
        app.patterns[0].lanes[0][0].lock.machine = MachineKind::FourOpFm as i16;
        let output = frame(&ctx, &mut app, Vec::new());
        assert!(visible(&output, "OPM register editor…"));
        assert!(!visible(&output, "Oversample FS77, legacy FM4 and Acid · Project"));
        app.instruments.opm.opz_lanes = 1;
        let output = frame(&ctx, &mut app, Vec::new());
        assert!(visible(&output, "OPZ / TX81Z register editor…"));
        assert!(!visible(&output, "Oversample FS77, legacy FM4 and Acid · Project"));
        app.instruments.opm.opz_lanes = 0;
        app.instruments.opm.legacy_lanes = 1;
        let output = frame(&ctx, &mut app, Vec::new());
        assert!(visible(&output, "Oversample FS77, legacy FM4 and Acid · Project"));
        assert!(visible(&output, "FM and Acid grit · Lane 1"));
        click_text(&ctx, &mut app, "Lane Patch");
        let output = frame(&ctx, &mut app, Vec::new());
        assert!(!visible(&output, "Oversample FS77, legacy FM4 and Acid · Project"));
        assert_eq!(app.lane_patches[0].machine, MachineKind::KickDrum);
    }

    #[test]
    fn routing_offers_a_lane_source_for_a_vast_step_lock() {
        use leviathan_core::rack_routing::LaneInput;

        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let patch = app.lane_patches[0];
        assert_eq!(patch.machine, MachineKind::KickDrum);
        app.cursor.select(0, 0, SubColumn::Note, false);
        app.patterns[0].lanes[0][0].lock.machine = MachineKind::VastFunSynth as i16;
        frame(&ctx, &mut app, tap(Key::Space, Modifiers::NONE));
        let output = frame(&ctx, &mut app, tap(Key::F4, Modifiers::NONE));
        let visible = |output: &egui::FullOutput, label| {
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
            })
        };
        assert!(app.playing);
        assert!(visible(&output, "Patch KICK · Step 00/00 VAST"));
        assert!(visible(&output, "Lane 1 input"));
        click_text(&ctx, &mut app, "Instrument");
        click_text(&ctx, &mut app, "Lane 2 into VAST");
        assert_eq!(app.instruments.routing.inputs[0], LaneInput::Lane(1));
        assert_eq!((app.cursor.lane, app.cursor.row), (0, 0));

        app.cursor.select(0, 3, SubColumn::Note, false);
        let output = frame(&ctx, &mut app, Vec::new());
        assert!(visible(&output, "Patch KICK · Step 00/03 KICK"));
        assert!(visible(&output, "Lane 2 into VAST"));

        let path = std::env::temp_dir().join(format!(
            "leviathan-step-routing-{}.leviathan.json",
            std::process::id()
        ));
        project::save(&path, app.project_snapshot()).unwrap();
        let restored = project::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(restored.instruments.routing.inputs[0], LaneInput::Lane(1));
        assert_eq!(restored.lane_patches[0], patch);
        assert_eq!(
            restored.patterns[0].lanes[0][0].lock.machine,
            MachineKind::VastFunSynth as i16
        );
    }

    #[test]
    fn scene_shader_return_controls_are_available_from_the_tracker() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.cursor.select(0, 0, SubColumn::Note, false);
        app.lane_patches[0] = LanePatch::for_machine(MachineKind::OtisTwin);
        frame(&ctx, &mut app, tap(Key::F6, Modifiers::NONE));
        click_text(&ctx, &mut app, "Off");
        click_text(&ctx, &mut app, "Lane 1 · OT2");
        click_text(&ctx, &mut app, "Return → Lookup");
        let route = app.project_snapshot().instruments.shader_bus.route;
        assert_eq!(route.lane, Some(0));
        assert!(route.feedback);

        let output = frame(&ctx, &mut app, tap(Key::F4, Modifiers::NONE));
        let visible = |label| {
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
            })
        };
        assert!(visible("Lookup"));
        assert!(visible("Shader — → — · OT2 FramePos"));
        assert_eq!((app.cursor.lane, app.cursor.row), (0, 0));
    }

    #[test]
    fn new_sessions_start_with_bbus_cycle_lock() {
        let ctx = egui::Context::default();
        let app = offline_app(&ctx);
        assert!(app.instruments.bbus.cycle_lock);
        assert!(app.instruments.otis.warm_tables);
        assert!(app.instruments.oversample.enabled);
        assert_eq!(app.instruments.bbus.grit_lanes(), 0);
        assert!(app.voice_calibration);
        for (patch, default) in app.lane_patches.iter().zip(default_lane_patches()) {
            assert_eq!(*patch, LanePatch::for_machine_with_calibration(default.machine));
        }
        // Saved with calibration on, so the session reopens the same way.
        assert!(app.project_snapshot().voice_calibration);
    }

    #[test]
    fn voice_deck_enables_note_gates_and_keeps_lane_one_shot_selection() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let mut old = app.project_snapshot();
        assert!(old.instruments.note_gates.enabled);
        old.instruments.note_gates = Default::default();
        app.install_project(old);
        frame(&ctx, &mut app, tap(Key::F2, Modifiers::NONE));

        click_text(&ctx, &mut app, "Use note gates");
        assert!(app.instruments.note_gates.enabled);
        click_text(&ctx, &mut app, "Lane 1 one-shot");
        assert!(app.instruments.note_gates.one_shot[0]);
        click_text(&ctx, &mut app, "Use note gates");
        assert!(!app.instruments.note_gates.enabled);
        click_text(&ctx, &mut app, "Use note gates");
        assert!(app.project_snapshot().instruments.note_gates.one_shot[0]);
    }

    #[test]
    fn editing_kit_gain_commits_the_velocity_and_undoes_in_one_step() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let (lane, row) = (app.cursor.lane, app.cursor.row);
        let step = &mut app.patterns[0].lanes[lane][row];
        step.active = true;
        step.lock.machine = MachineKind::OtisKit as i16;
        step.velocity = 110;

        frame(&ctx, &mut app, tap(Key::F2, Modifiers::NONE));
        click_text(&ctx, &mut app, "-9.75 dB");
        frame(&ctx, &mut app, vec![Event::Text("-18".into())]);
        assert_eq!(app.patterns[0].lanes[lane][row].velocity, 110);
        frame(&ctx, &mut app, vec![Event::Text(".75 dB".into())]);
        frame(&ctx, &mut app, tap(Key::Enter, Modifiers::NONE));
        assert_eq!(app.patterns[0].lanes[lane][row].velocity, 94);
        frame(&ctx, &mut app, tap(Key::Z, Modifiers::COMMAND));
        assert_eq!(app.patterns[0].lanes[lane][row].velocity, 110);
    }

    #[test]
    fn twin_step_controls_share_a_lock_and_inherit_the_original_after_clearing() {
        use leviathan_dsp::TwinLoopMode;

        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let (lane, row) = (app.cursor.lane, app.cursor.row);
        let slot = param_ui::MODE_GRIT_SLOT;
        app.lane_patches[lane] = LanePatch::for_machine(MachineKind::OtisTwin);
        app.lane_patches[lane].params[slot] = 0.28;
        app.patterns[0].lanes[lane][row].lock = SoundLock::default();
        frame(&ctx, &mut app, tap(Key::F2, Modifiers::NONE));

        click_text(&ctx, &mut app, "82.35%");
        frame(&ctx, &mut app, tap(Key::Enter, Modifiers::NONE));
        assert!(!app.patterns[0].lanes[lane][row].lock.has_param(slot));

        click_text(&ctx, &mut app, "One shot");
        click_text(&ctx, &mut app, "Bidirectional");
        let lock = app.patterns[0].lanes[lane][row].lock;
        assert_eq!(lock.mask, 1 << slot);
        let (mode, grit) = TwinLoopMode::decode(lock.values[slot]);
        assert_eq!(mode, TwinLoopMode::Bidir);
        assert!((grit - TwinLoopMode::decode(0.28).1).abs() < 1e-6);

        click_text(&ctx, &mut app, "82.35%");
        frame(&ctx, &mut app, vec![Event::Text("100".into())]);
        frame(&ctx, &mut app, tap(Key::Enter, Modifiers::NONE));
        let raw = app.patterns[0].lanes[lane][row].lock.values[slot];
        let (mode, grit) = TwinLoopMode::decode(raw);
        assert_eq!(mode, TwinLoopMode::Bidir);
        assert!((grit - 1.0).abs() < 1e-6);

        click_text(&ctx, &mut app, "Clear Locks");
        let lock = app.patterns[0].lanes[lane][row].lock;
        assert_eq!(lock.mask, 0);
        assert_eq!(app.lane_patches[lane].resolve_lock(&lock).values[slot], 0.28);
    }

    #[test]
    fn selecting_and_editing_patterns_keeps_the_deck_and_pause_position() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.apply_arrangement_action(&ctx, ArrangementAction::AddPattern { clone: true });
        frame(&ctx, &mut app, vec![key(Key::F7, Modifiers::NONE)]);
        assert_eq!(app.deck, Deck::Song);
        frame(&ctx, &mut app, vec![key(Key::ArrowDown, Modifiers::NONE)]);
        assert_eq!(app.deck, Deck::Song);
        assert_eq!(app.cursor.row, 1);
        assert!(!app.follow_playback);
        assert_eq!(app.latest_song.pattern, 0);
        assert_eq!(app.selected_pattern, 1);

        frame(&ctx, &mut app, tap(Key::Space, Modifiers::SHIFT));
        assert!(app.playing);
        assert_eq!(app.latest_song.pattern, 1);
        assert_eq!(app.transport_position, (0.25, 1));
        frame(&ctx, &mut app, tap(Key::Space, Modifiers::NONE));
        assert!(!app.playing);
        let paused = app.transport_position;
        app.apply_arrangement_action(&ctx, ArrangementAction::Select(0));
        frame(&ctx, &mut app, tap(Key::Space, Modifiers::NONE));
        assert!(app.playing);
        assert_eq!(app.transport_position, paused);
        assert_eq!(app.latest_song.pattern, 1);
        assert_eq!(app.selected_pattern, 0);
    }

    #[test]
    fn playback_follow_preserves_the_lane_row_and_deck() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.apply_arrangement_action(&ctx, ArrangementAction::AddPattern { clone: true });
        frame(&ctx, &mut app, vec![key(Key::F4, Modifiers::NONE)]);
        frame(&ctx, &mut app, vec![key(Key::Space, Modifiers::NONE)]);
        assert_eq!(app.selected_pattern, 1);
        app.follow_playback = true;
        frame(&ctx, &mut app, vec![key(Key::ArrowDown, Modifiers::NONE)]);
        assert_eq!(app.selected_pattern, 1);
        let edit = (app.cursor.lane, app.cursor.row);
        frame(&ctx, &mut app, Vec::new());
        assert_eq!(app.selected_pattern, 0);
        assert_eq!((app.cursor.lane, app.cursor.row), edit);
        assert_eq!(app.deck, Deck::Routing);

        app.apply_arrangement_action(&ctx, ArrangementAction::Select(1));
        frame(&ctx, &mut app, Vec::new());
        assert_eq!(app.selected_pattern, 1);
        assert!(!app.follow_playback);
    }

    #[test]
    fn offline_clock_advances_with_time_instead_of_egui_passes() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.toggle_playing();
        app.advance_offline_transport(1.0);
        let first = app.transport_position;
        app.advance_offline_transport(1.0 + 1.0 / 120.0);
        assert_eq!(app.transport_position, first);
        app.advance_offline_transport(1.1);
        assert!((app.transport_position.0 - 0.22).abs() < 1e-9);
    }

    #[test]
    fn opening_decks_preserves_unsnapped_project_values() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.patterns[0].swing = 0.552;
        app.bender_params.shift_norm = 0.513;
        app.patterns[0].lanes[0][0].lock.mask = 1;
        app.patterns[0].lanes[0][0].lock.values[0] = 1.25;
        app.cursor.select(0, 0, SubColumn::Note, false);
        let before = app.patterns[0].lanes[0][0];
        frame(&ctx, &mut app, tap(Key::F2, Modifiers::NONE));
        frame(&ctx, &mut app, tap(Key::F3, Modifiers::NONE));
        assert_eq!(app.patterns[0].swing, 0.552);
        assert_eq!(app.bender_params.shift_norm, 0.513);
        assert_eq!(app.patterns[0].lanes[0][0], before);
        assert_eq!(app.histories[0].undo_len(), 0);
    }

    #[test]
    fn midi_step_record_preserves_locks_and_uses_the_tracker_edit_step() {
        use midi::MidiKey;

        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.cursor.select(4, 0, SubColumn::Note, false);
        app.cursor.edit_step = 2;
        let before = app.patterns[0].lanes[4][0];
        let first = MidiEvent::NoteOn {
            key: MidiKey { channel: 1, note: 1 },
            velocity: 19,
        };
        app.midi.inject(first);
        frame(&ctx, &mut app, Vec::new());
        assert_eq!(app.patterns[0].lanes[4][0], before);

        app.midi.record_armed = true;
        app.midi.inject(first);
        app.midi.inject(MidiEvent::NoteOn {
            key: MidiKey {
                channel: 1,
                note: 127,
            },
            velocity: 126,
        });
        frame(&ctx, &mut app, Vec::new());
        let notes = &app.patterns[0].lanes[4];
        assert_eq!(
            (notes[0].midi, notes[0].velocity, notes[0].lock),
            (1, 19, before.lock)
        );
        assert!(notes[0].active && !notes[0].air);
        assert_eq!(
            (notes[2].midi, notes[2].velocity, app.cursor.row),
            (127, 126, 4)
        );
        let command = Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        };
        frame(&ctx, &mut app, vec![key(Key::Z, command)]);
        assert!(!app.patterns[0].lanes[4][2].active);

        app.midi.inject(MidiEvent::Start);
        frame(&ctx, &mut app, Vec::new());
        assert!(app.playing);
        app.midi.inject(MidiEvent::Stop);
        frame(&ctx, &mut app, Vec::new());
        assert!(!app.playing);
        app.midi.inject(MidiEvent::Continue);
        frame(&ctx, &mut app, Vec::new());
        assert!(app.playing);
    }

    #[test]
    fn ramp_shortcut_is_one_bulk_update_and_one_undo_step() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let (tx, mut rx) = rtrb::RingBuffer::new(16);
        app.audio = AudioControl::new(tx);
        app.offline_player = None;
        app.cursor.select(1, 0, SubColumn::Velocity, false);
        app.cursor.select(1, 4, SubColumn::Velocity, true);
        app.patterns[0].lanes[1][0].velocity = 20;
        app.patterns[0].lanes[1][4].velocity = 100;
        let before = app.patterns[0].lanes[1];
        frame(&ctx, &mut app, vec![key(Key::I, Modifiers::CTRL)]);
        assert_eq!(app.histories[0].undo_len(), 1);
        assert_eq!(app.patterns[0].lanes[1][2].velocity, 60);
        let mut updates = 0;
        while let Ok(command) = rx.pop() {
            if let AudioCommand::SetPattern { index, pattern } = command {
                updates += 1;
                assert_eq!(index, 0);
                assert_eq!(pattern.lanes[1][2].velocity, 60);
            }
        }
        assert_eq!(updates, 1);
        frame(&ctx, &mut app, vec![key(Key::Z, Modifiers::COMMAND)]);
        assert_eq!(app.patterns[0].lanes[1], before);
        frame(&ctx, &mut app, vec![key(Key::Y, Modifiers::COMMAND)]);
        assert_eq!(app.patterns[0].lanes[1][2].velocity, 60);
    }

    #[test]
    fn scale_lock_applies_to_keyboard_entry_and_midi_step_recording() {
        use midi::MidiKey;
        use tracker_edit::Scale;

        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.cursor.select(4, 0, SubColumn::Note, false);
        app.cursor.scale_lock.scale = Scale::Major;
        frame(&ctx, &mut app, vec![key(Key::S, Modifiers::NONE)]);
        assert_eq!(app.patterns[0].lanes[4][0].midi, 60);
        app.midi.record_armed = true;
        app.midi.inject(MidiEvent::NoteOn {
            key: MidiKey {
                channel: 0,
                note: 63,
            },
            velocity: 95,
        });
        frame(&ctx, &mut app, Vec::new());
        let recorded = app.patterns[0].lanes[4][1];
        assert_eq!((recorded.midi, recorded.velocity), (62, 95));
    }

    #[test]
    fn midi_file_pattern_import_undo_redo_includes_tempo_and_grid() {
        let path = std::env::temp_dir().join(format!("leviathan-t14-{}.mid", std::process::id()));
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let original = app.patterns[0].clone();
        let original_bpm = app.bpm;
        let mut exported = Pattern {
            length: 8,
            rate: PlaybackRate::Half,
            ..Pattern::default()
        };
        exported.lanes[4][6] = NoteCell {
            active: true,
            midi: 73,
            velocity: 95,
            ..NoteCell::default()
        };
        let file_bpm = 123.456_789;
        smf::save(&path, &[&exported], file_bpm, smf::Format::MultiTrack).unwrap();
        app.apply_midi_file(MidiFileAction::Import {
            path: path.clone(),
            destination: MidiDestination::Pattern,
            rate: PlaybackRate::OneX,
            use_tempo: true,
        });
        std::fs::remove_file(&path).unwrap();
        assert_eq!(app.histories[0].undo_len(), 1);
        assert_eq!(app.patterns[0].lanes[4][6], exported.lanes[4][6]);
        assert_eq!(app.patterns[0].rate, PlaybackRate::Half);
        assert_eq!(app.bpm, file_bpm);
        assert_eq!(
            app.offline_player.as_ref().unwrap().evaluator.config.bpm,
            file_bpm
        );

        frame(&ctx, &mut app, vec![key(Key::Z, Modifiers::COMMAND)]);
        assert_eq!(app.patterns[0].lanes, original.lanes);
        assert_eq!(app.patterns[0].length, original.length);
        assert_eq!(app.bpm, original_bpm);
        assert_eq!(
            app.offline_player.as_ref().unwrap().evaluator.config.bpm,
            original_bpm
        );

        frame(&ctx, &mut app, vec![key(Key::Y, Modifiers::COMMAND)]);
        assert_eq!(app.patterns[0].lanes, exported.lanes);
        assert_eq!(app.patterns[0].length, exported.length);
        assert_eq!(app.bpm, file_bpm);
    }

    #[test]
    fn midi_chain_append_preserves_existing_patterns_and_checks_capacity() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        let original = app.patterns[0].lanes;
        let bpm = app.bpm;
        app.apply_arrangement_action(&ctx, ArrangementAction::AppendToChain);
        let make_import = || {
            let mut chain = PatternChain::default();
            for index in [0, 1, 0] {
                chain.push(index);
            }
            smf::Import {
                patterns: vec![Pattern::default(), Pattern::default()],
                chain,
                bpm: 104.0,
                dropped_notes: 0,
                tempo_changes: false,
            }
        };
        app.import_midi(make_import(), MidiDestination::AppendChain, false)
            .unwrap();
        assert_eq!(app.chain.as_slice(), &[0, 1, 2, 1]);
        assert_eq!(app.patterns[0].lanes, original);
        assert_eq!(app.bpm, bpm);
        app.patterns
            .resize_with(project::PATTERN_BANK_CAPACITY - 1, Pattern::default);
        let count = app.patterns.len();
        app.histories.resize_with(count, EditHistory::default);
        assert!(app
            .import_midi(make_import(), MidiDestination::AppendChain, true)
            .is_err());
        assert_eq!(app.chain.as_slice(), &[0, 1, 2, 1]);
        assert_eq!(app.patterns.len(), count);
        assert_eq!(app.bpm, bpm);
    }

    #[test]
    fn midi_chain_can_open_with_a_full_bank_of_patterns() {
        let path =
            std::env::temp_dir().join(format!("leviathan-t14-chain-{}.mid", std::process::id()));
        let ctx = egui::Context::default();
        let mut source = offline_app(&ctx);
        source.patterns = (0..project::PATTERN_BANK_CAPACITY)
            .map(|index| {
                let mut pattern = Pattern {
                    length: 4,
                    ..Pattern::default()
                };
                pattern.lanes[0][0] = NoteCell {
                    active: true,
                    midi: 60 + index as u8,
                    ..NoteCell::default()
                };
                pattern
            })
            .collect();
        for index in 0..source.patterns.len() {
            source.chain.push(index as u8);
        }
        source.apply_midi_file(MidiFileAction::Export {
            path: path.clone(),
            scope: smf::Scope::Chain,
            format: smf::Format::SingleTrack,
        });

        let mut app = offline_app(&ctx);
        app.master_send = 0.35;
        app.apply_midi_file(MidiFileAction::Import {
            path: path.clone(),
            destination: MidiDestination::OpenChain,
            rate: PlaybackRate::EightX,
            use_tempo: true,
        });
        std::fs::remove_file(path).unwrap();
        assert_eq!(app.patterns.len(), project::PATTERN_BANK_CAPACITY);
        assert_eq!(app.histories.len(), app.patterns.len());
        assert_eq!(app.chain, source.chain);
        assert_eq!(app.bpm, source.bpm);
        assert_eq!(app.master_send, 0.35);
        for (actual, expected) in app.patterns.iter().zip(&source.patterns) {
            assert_eq!(
                (actual.length, actual.rate),
                (expected.length, expected.rate)
            );
            assert_eq!(actual.lanes, expected.lanes);
        }
    }

    #[test]
    fn opening_a_smaller_project_refreshes_the_tracker_selection_in_the_same_frame() {
        for passes in [1, 2] {
            for bank_len in [1, 2] {
                let path = std::env::temp_dir().join(format!(
                    "leviathan-open-smaller-{}-{passes}-{bank_len}.leviathan.json",
                    std::process::id()
                ));
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::new(passes).unwrap());
                let mut app = offline_app(&ctx);
                app.deck = Deck::Grid;
                let mut replacement = app.project_snapshot();
                replacement.patterns = vec![Pattern::default(); bank_len];
                replacement.selected_pattern = 0;
                replacement.chain = PatternChain::default();
                replacement.patterns[0].lanes[0][0].active = true;
                replacement.patterns[0].lanes[0][0].midi = 73;
                if bank_len > 1 {
                    replacement.patterns[1].lanes[0][0].active = true;
                    replacement.patterns[1].lanes[0][0].midi = 85;
                }
                let expected = replacement.patterns[0].lanes;
                project::save(&path, replacement).unwrap();

                let mut previous = app.project_snapshot();
                previous.patterns = vec![Pattern::default(); bank_len + 1];
                previous.selected_pattern = bank_len;
                previous.chain = PatternChain::default();
                app.install_project(previous);
                for _ in 0..3 { frame(&ctx, &mut app, Vec::new()); }
                assert_eq!(app.selected_pattern, bank_len);
                let generation = app.project_generation;

                frame(&ctx, &mut app, tap(Key::O, Modifiers::COMMAND));
                assert!(app.project_ui.dialog_open());
                frame(&ctx, &mut app, vec![Event::Text(path.to_string_lossy().into_owned())]);
                // Open is applied after the workspace bar has already read the
                // old selection, but before the tracker draws in this update.
                let output = frame(&ctx, &mut app, tap(Key::Enter, Modifiers::NONE));
                std::fs::remove_file(path).unwrap();
                assert!(!app.project_ui.dialog_open());
                assert_eq!(app.project_generation, generation + 1);
                assert_eq!((app.patterns.len(), app.histories.len()), (bank_len, bank_len));
                assert_eq!(app.selected_pattern, 0);
                assert_eq!(app.patterns[0].lanes, expected);
                let label = format!("{} ", midi_label(73));
                assert!(output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
                }), "the confirm frame must draw the new selection, not clamp the old index");
                assert_eq!(app.histories[0].undo_len(), 0);
                frame(&ctx, &mut app, Vec::new());
            }
        }
    }

    #[test]
    fn save_and_open_shortcuts_restore_the_tracker_session() {
        let path = std::env::temp_dir().join(format!(
            "leviathan-ui-{}.leviathan.json",
            std::process::id()
        ));
        let cmd = Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        };
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.master_send = 0.35;
        let bender_params = BenderParams {
            shift_norm: 0.76,
            freeze: true,
            ..BenderParams::default()
        };
        app.bender_params = bender_params;
        app.lane_mix.channels[3].0.fx_send = 0.48;
        frame(
            &ctx,
            &mut app,
            vec![
                key(Key::Num2, Modifiers::ALT),
                key(Key::Num4, Modifiers::ALT | Modifiers::SHIFT),
            ],
        );
        assert_eq!(app.lane_mix.mute_mask, 0b10);
        assert_eq!(app.lane_mix.solo_mask, 0b1000);
        app.apply_arrangement_action(&ctx, ArrangementAction::AppendToChain);
        app.apply_arrangement_action(&ctx, ArrangementAction::AddPattern { clone: true });
        app.apply_arrangement_action(&ctx, ArrangementAction::SetRate(PlaybackRate::Half));
        app.apply_arrangement_action(&ctx, ArrangementAction::AppendToChain);

        frame(&ctx, &mut app, vec![key(Key::S, cmd)]);
        assert!(app.project_ui.dialog_open());
        frame(
            &ctx,
            &mut app,
            vec![
                key(Key::A, cmd),
                Event::Text(path.to_string_lossy().into_owned()),
            ],
        );
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(!app.project_ui.dialog_open());
        assert!(path.is_file());
        drop(app);

        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        frame(&ctx, &mut app, vec![key(Key::O, cmd)]);
        assert!(app.project_ui.dialog_open());
        frame(
            &ctx,
            &mut app,
            vec![Event::Text(path.to_string_lossy().into_owned())],
        );
        frame(&ctx, &mut app, vec![key(Key::Enter, Modifiers::NONE)]);
        std::fs::remove_file(path).unwrap();
        assert_eq!(app.master_send, 0.35);
        assert_eq!(app.bender_params, bender_params);
        assert_eq!(app.lane_mix.channels[3].0.fx_send, 0.48);
        assert_eq!(app.lane_mix.mute_mask, 0b10);
        assert_eq!(app.lane_mix.solo_mask, 0b1000);
        frame(&ctx, &mut app, Vec::new());
        frame(&ctx, &mut app, vec![key(Key::Num0, Modifiers::ALT)]);
        assert_eq!((app.lane_mix.mute_mask, app.lane_mix.solo_mask), (0, 0));
        assert_eq!(app.lane_mix.channels[3].0.fx_send, 0.48);
        assert_eq!(app.selected_pattern, 1);
        assert_eq!(app.patterns[1].rate, PlaybackRate::Half);
        assert_eq!(app.chain.as_slice(), &[0, 1]);
        assert!(!app.playing);
    }

    #[test]
    fn patch_editor_project_roundtrip_preserves_graph_and_layout() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.patch_studio_ui.layout = patch_studio_ui::PatchLayoutMode::RightWindow;
        app.patch_studio_ui.graph = leviathan_dsp::patchbay::PatchGraph::preset_genesis_1996_crt();
        let encoded=project::encode(app.project_snapshot()).unwrap();
        let decoded=project::decode(&encoded).unwrap();
        let saved=decoded.instruments.patch_studio;
        assert_eq!(saved.layout,patch_studio_ui::PatchLayoutMode::RightWindow);
        assert_eq!((saved.nodes.len(),saved.cables.len()),(3,4));
        assert!(saved.is_valid());
    }

    #[test]
    fn bessel_membrane_and_beater_impulse_roundtrip_and_export_distinct_drums() {
        let ctx = egui::Context::default();
        let mut app = offline_app(&ctx);
        app.lane_patches[0] = LanePatch::for_machine(MachineKind::ElectroPerc);
        app.lane_patches[1] = LanePatch::for_machine(MachineKind::ElectroPerc);
        app.instruments.perc.test_bessel(0, leviathan_dsp::bessel_membrane::MembranePreset::TightFieldSnare);
        app.instruments.perc.test_beater(1, leviathan_dsp::beater_impulse::BeaterPreset::IndustrialAnvil);

        app.cursor.select(0, 0, SubColumn::Note, false);
        let _ = frame(&ctx, &mut app, tap(Key::F2, Modifiers::NONE));
        click_text(&ctx, &mut app, "Percussion: Bessel membrane…");
        let ui_out = frame(&ctx, &mut app, Vec::new());
        assert!(ui_out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("Tension glide"))));

        let encoded = project::encode(app.project_snapshot()).expect("encodes percussion project");
        let mut decoded = project::decode(&encoded).expect("decodes percussion project");
        assert_eq!(decoded.instruments.perc.lanes[0].engine, perc_ui::Engine::BesselMembrane);
        assert_eq!(decoded.instruments.perc.lanes[1].engine, perc_ui::Engine::BeaterImpulse);

        decoded.patterns[0].length = 8;
        let mut classic = project::decode(&encoded).unwrap();
        classic.patterns[0].length = 8;
        classic.instruments.perc = perc_ui::PercSettings::default();

        let tmp = std::env::temp_dir().join(format!("lev_perc_exp_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let p_new = tmp.join("new_drums.wav");
        let p_old = tmp.join("classic_drums.wav");
        let settings = export::ExportSettings { tail_seconds: 0.05, ..export::ExportSettings::default() };
        export::ExportJob::start(decoded, false, export::ExportRequest { settings, destination: p_new.clone() }).unwrap().finish().unwrap();
        export::ExportJob::start(classic, false, export::ExportRequest { settings, destination: p_old.clone() }).unwrap().finish().unwrap();
        assert_ne!(std::fs::read(&p_new).unwrap(), std::fs::read(&p_old).unwrap());
        let _ = std::fs::remove_dir_all(&tmp);
    }

}
