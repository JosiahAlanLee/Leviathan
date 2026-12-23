#[cfg(target_os = "android")]
mod android_files;
#[cfg(target_os = "android")]
mod android_orientation;
mod audio;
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
mod patch_studio_ui;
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
    // Stop the callback before dropping the UI's retained command snapshots.
    _audio_stream: Option<cpal::Stream>,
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
        ) -> Result<(cpal::Stream, String, u32), String>,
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
                self.instruments.perc.lanes[lane].engine,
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
            self.instruments.perc.lanes[lane].engine,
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
