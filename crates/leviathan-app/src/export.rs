#[cfg(target_os="linux")]
#[path="sc_nrt.rs"]
mod sc_nrt;
use std::fs::{self, File};
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use leviathan_core::{EngineConfig, LaunchTarget, SongPlayer, NUM_LANES};
use leviathan_dsp::{echo, CaptureSamples, LanePatch, StereoDelay};

use crate::clip_lanes;
use crate::project::Project;
use crate::probes::{NodeFrames, OfflineProbes, ProbePosition, ProbeRequest};
use crate::shader_bus::{ReturnFrame, CV_CHANNELS};
use crate::wav::{StereoWav, WavEncoding, WavWriter};

pub const SAMPLE_RATES: [u32; 3] = [44_100, 48_000, 96_000];
pub const MAX_END_FADE_SECONDS: f64 = 60.0;
pub const LIVE_OPTICAL_EXPORT_MESSAGE: &str = "Live optical audio cannot be reproduced by offline export. In Samples (F5), record Master mix and Keep capture; then disable Optical Visual → Audio and play that capture through a SMPL lane using Capture sample. Mute the original lanes when replaying the complete master to avoid doubling them.";
const BENDER_STEM_NAME: &str = "bend.wav";
const SHADER_CV_NAME: &str = "shader-bytebus.wav";

fn stem_filename(lane: usize, patch: &LanePatch) -> String {
    format!("{lane}-{}.wav", patch.machine.slug())
}

fn project_stem_filename(project: &Project, lane: usize, patch: &LanePatch) -> String {
    if project.instruments.clip_lanes.as_ref().is_some_and(|clips| clips.has_lane(lane)) {
        format!("{lane}-clip.wav")
    } else {
        stem_filename(lane, patch)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ExportSource {
    Pattern,
    Chain,
}

impl ExportSource {
    pub fn target(self, selected_pattern: usize) -> LaunchTarget {
        match self {
            Self::Pattern => LaunchTarget::Pattern(selected_pattern),
            Self::Chain => LaunchTarget::Chain,
        }
    }
}

#[derive(Clone, Copy)]
pub struct ExportSettings {
    pub source: ExportSource,
    pub encoding: WavEncoding,
    pub sample_rate: u32,
    pub loops: u32,
    pub tail_seconds: f64,
    /// Linear audio fade in seconds, from 0 (off) through 60, including the tail.
    /// It adds no time; a fade longer than the file spans the whole file.
    pub end_fade_seconds: f64,
    pub stems: bool,
    pub shader_cv: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            source: ExportSource::Pattern,
            encoding: WavEncoding::Pcm16,
            sample_rate: 48_000,
            loops: 1,
            tail_seconds: 0.5,
            end_fade_seconds: 0.0,
            stems: false,
            shader_cv: false,
        }
    }
}

impl ExportSettings {
    pub fn uses_folder(self) -> bool {
        self.stems || self.shader_cv
    }

    pub fn max_frames(self) -> u32 {
        let master = self.encoding.max_frames();
        if self.shader_cv {
            master.min(WavEncoding::Float32.max_frames_for(CV_CHANNELS as u16))
        } else {
            master
        }
    }
}

pub struct ExportRequest {
    pub settings: ExportSettings,
    pub destination: PathBuf,
}

#[cfg(not(target_os = "android"))]
pub(crate) fn estimate_duration_seconds(project: &Project, settings: ExportSettings) -> Option<f64> {
    let plan = RenderPlan::new(project, settings).ok()?;
    Some(plan.frames as f64 / f64::from(settings.sample_rate.max(1)))
}

#[derive(Clone, Copy)]
struct RenderPlan {
    settings: ExportSettings,
    target: LaunchTarget,
    music_frames: u32,
    frames: u32,
    end_fade_frames: u32,
}

impl RenderPlan {
    fn new(project: &Project, settings: ExportSettings) -> io::Result<Self> {
        if !settings.end_fade_seconds.is_finite()
            || !(0.0..=MAX_END_FADE_SECONDS).contains(&settings.end_fade_seconds)
        {
            return Err(invalid("End fade must be between 0 and 60 seconds (0 disables it)"));
        }
        if !SAMPLE_RATES.contains(&settings.sample_rate)
            || settings.loops == 0
            || !settings.tail_seconds.is_finite()
            || settings.tail_seconds < 0.0
            || !(40.0..=240.0).contains(&project.bpm)
        {
            return Err(invalid("Invalid WAV export settings"));
        }
        let target = settings.source.target(project.selected_pattern);
        let duration = match target {
            LaunchTarget::Pattern(index) => {
                let pattern = project
                    .patterns
                    .get(index)
                    .ok_or_else(|| invalid("Select a pattern to export"))?;
                pattern.duration_beats()
            }
            LaunchTarget::Chain => {
                let entries = project.chain.as_slice();
                if entries.is_empty() {
                    return Err(invalid("Add a pattern to the chain before exporting it"));
                }
                let mut duration = 0.0;
                for (index, _, _) in project.chain.passes() {
                    let pattern = project
                        .patterns
                        .get(usize::from(index))
                        .ok_or_else(|| invalid("Pattern chain contains a missing pattern"))?;
                    duration += pattern.duration_beats();
                }
                duration
            }
        };
        if settings.shader_cv && project.instruments.shader_bus.take_for(target).is_none() {
            return Err(invalid("Select the pattern or chain of the recorded shader take"));
        }

        let beats = duration * f64::from(settings.loops);
        let rate = f64::from(settings.sample_rate);
        let estimate = (beats * (60.0 * rate) / project.bpm).ceil();
        let tail = (settings.tail_seconds * rate).round();
        let max_frames = settings.max_frames();
        if estimate + tail > f64::from(max_frames) {
            return Err(invalid("Export exceeds RIFF/WAV size"));
        }
        let mut music_frames = estimate as u32;
        // Match the live sample clock at integer boundaries, including floating-point rounding.
        let beat_at = |sample: u32| f64::from(sample) * project.bpm / (60.0 * rate);
        if music_frames > 0 && beat_at(music_frames - 1) >= beats {
            music_frames -= 1;
        }
        if beat_at(music_frames) < beats {
            music_frames += 1;
        }
        let frames = music_frames + tail as u32;
        if frames > max_frames {
            return Err(invalid("Export exceeds RIFF/WAV size"));
        }
        let end_fade = if project.instruments.clip_lanes.is_some() {
            settings.end_fade_seconds.max(clip_lanes::DECLICK_MS * 0.001)
        } else {
            settings.end_fade_seconds
        };
        let end_fade_frames = if end_fade > 0.0 {
            // Even a positive sub-sample request silences the final sample.
            (end_fade * rate).round().max(1.0).min(f64::from(frames)) as u32
        } else {
            0
        };
        Ok(Self {
            settings,
            target,
            music_frames,
            frames,
            end_fade_frames,
        })
    }

    fn end_fade_gain(self, frame: u32) -> Option<f32> {
        if self.end_fade_frames == 0 || frame < self.frames - self.end_fade_frames {
            return None;
        }
        if self.end_fade_frames == 1 {
            return Some(0.0);
        }
        Some((self.frames - 1 - frame) as f32 / (self.end_fade_frames - 1) as f32)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Output {
    Wav,
    #[cfg(not(target_os = "android"))]
    Movie,
    #[cfg(not(target_os = "android"))]
    Release,
}

pub struct ExportJob {
    worker: JoinHandle<io::Result<PathBuf>>,
    /// Closed on this thread, after the worker has let go of their audio halves.
    plugins: Vec<leviathan_plugins::Plugin>,
    written: Arc<AtomicU32>,
    total_frames: u32,
}

impl ExportJob {
    pub fn start(project: Project, fill: bool, request: ExportRequest) -> io::Result<Self> {
        Self::launch(project, fill, request, Output::Wav)
    }

    #[cfg(not(target_os="android"))]
    pub fn movie(project: Project, fill: bool, request: ExportRequest) -> io::Result<Self> {
        if request.settings.uses_folder() || !request.destination.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("mp4")) {
            return Err(invalid("A/V export needs a new .mp4 file without stems or CV"));
        }
        Self::launch(project, fill, request, Output::Movie)
    }

    #[cfg(not(target_os = "android"))]
    pub fn release(project: Project, fill: bool, request: ExportRequest) -> io::Result<Self> {
        Self::launch(project, fill, request, Output::Release)
    }

    fn launch(project: Project, fill: bool, mut request: ExportRequest, output: Output) -> io::Result<Self> {
        let movie = output != Output::Wav;
        if movie { request.settings.encoding = WavEncoding::Pcm24; }
        if project.instruments.optical_reader.enabled {
            return Err(invalid(LIVE_OPTICAL_EXPORT_MESSAGE));
        }
        let plan = RenderPlan::new(&project, request.settings)?;
        let (plugins, stages) = crate::plugin_ui::prepare_offline(&project, plan.settings.sample_rate)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let written = Arc::new(AtomicU32::new(0));
        let progress = Arc::clone(&written);
        let worker = thread::Builder::new()
            .name(if movie { "leviathan-av-export" } else { "leviathan-wav-export" }.into())
            .spawn(move || {
                write_outputs_observed(&project, fill, plan, &request.destination, &progress, None, output, stages)?;
                Ok(request.destination)
            })?;
        Ok(Self {
            worker,
            plugins,
            written,
            total_frames: plan.frames,
        })
    }

    pub fn progress(&self) -> f32 {
        self.written.load(Ordering::Relaxed) as f32 / self.total_frames as f32
    }

    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn finish(self) -> io::Result<PathBuf> {
        let result = self.worker.join();
        drop(self.plugins);
        result.map_err(|_| io::Error::other("WAV export worker stopped unexpectedly"))?
    }
}

#[cfg(test)]
fn render(
    project: &Project,
    fill: bool,
    plan: RenderPlan,
    progress: &AtomicU32,
    mut write: impl FnMut([f32; 2], &[[f32; 2]; NUM_LANES], [f32; 2], ReturnFrame) -> io::Result<()>,
) -> io::Result<()> {
    render_observed(project, fill, plan, progress, None, #[cfg(not(target_os="android"))] None, Vec::new(), |master, stems, wet, _, _, cv| write(master, stems, wet, cv))
}

#[cfg(not(target_os = "android"))]
pub(crate) fn render_with_probes(
    project: Project, settings: ExportSettings, wav: Option<PathBuf>, probes: ProbeRequest,
) -> io::Result<()> {
    if project.instruments.optical_reader.enabled {
        return Err(invalid(LIVE_OPTICAL_EXPORT_MESSAGE));
    }
    let plan = RenderPlan::new(&project, settings)?;
    // Held until the worker is joined below.
    let (_plugins, stages) = crate::plugin_ui::prepare_offline(&project, plan.settings.sample_rate)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    thread::Builder::new().name("leviathan-probe-export".into())
        .spawn(move || {
            let progress = AtomicU32::new(0);
            if let Some(destination) = wav {
                write_outputs_observed(&project, false, plan, &destination, &progress, Some(probes), Output::Wav, stages)
            } else {
                render_observed(&project, false, plan, &progress, Some(probes), None, stages, |_, _, _, _, _, _| Ok(()))
            }
        })?
        .join().map_err(|_| io::Error::other("Probe render worker stopped unexpectedly"))?
}

// Direct, groups A–D and the actual shared delay. Echo/BEND already has a writer.
const BUS_FILES: [&str; 7] = ["direct.wav", "group_a.wav", "group_b.wav",
    "group_c.wav", "group_d.wav", "delay_return.wav", "convolution_return.wav"];
type BusFrames = [[f32; 2]; BUS_FILES.len()];

fn render_observed(
    project: &Project,
    fill: bool,
    plan: RenderPlan,
    progress: &AtomicU32,
    probes: Option<ProbeRequest>,
    #[cfg(not(target_os="android"))] mut movie: Option<&mut crate::gpu_view::movie::Movie>,
    plugins: crate::plugin_ui::Stages,
    mut write: impl FnMut([f32; 2], &[[f32; 2]; NUM_LANES], [f32; 2], [f32; 2], &BusFrames, ReturnFrame) -> io::Result<()>,
) -> io::Result<()> {
    let gates = project.instruments.note_gates;
    let clips = project.instruments.clip_lanes.as_ref()
        .map(|library| clip_lanes::Prepared::new(library, plan.settings.sample_rate));
    let mut clip_player = clip_lanes::Player::default();
    let clock = || {
        let mut player = SongPlayer::new(EngineConfig {
            bpm: project.bpm,
            sample_rate: f64::from(plan.settings.sample_rate),
            ..EngineConfig::default()
        });
        player.evaluator.set_retrigger_held_notes(gates.enabled);
        if let Some(clips) = &clips {player.evaluator.set_note_event_lanes(clips.mask());}
        player.set_chain(project.chain);
        player.launch(plan.target,project.patterns.len());
        player.evaluator.fill_active=fill;
        player.evaluator.playing=true;
        player
    };
    let mut player = clock();
    #[cfg(target_os="linux")]
    let mut sc = sc_nrt::Returns::prepare(project,plan,clock)?;
    #[cfg(not(target_os="linux"))]
    if project.instruments.supercollider.as_ref().is_some_and(|sc| sc.active) {
        return Err(io::Error::other("Active SuperCollider lanes require the Linux offline renderer"));
    }
    let mut rack = crate::boxed_rack(plan.settings.sample_rate as f32);
    project.load_sample_bank(&mut rack.sample_bank);
    rack.set_lane_audible_mask(project.lane_mix.audible_mask());
    rack.set_lane_channels(project.lane_mix.dsp_channels());
    rack.set_mix_buses(project.lane_mix.mix_buses.settings());
    rack.set_all_lane_dynamics(project.lane_mix.lane_dynamics.map(|settings| settings.0));
    rack.set_lane_patches(project.lane_patches);
    rack.set_voice_calibration(project.voice_calibration);
    rack.set_note_release_lanes(gates.release_lanes());
    rack.set_lane_sweeps(project.instruments.lane_sweeps);
    rack.set_lane_inserts(project.instruments.lane_inserts);
    rack.set_mixer_eq(project.instruments.mixer_eq);
    rack.set_mixer_drive(project.instruments.mixer_drive);
    rack.set_release_spillover(project.instruments.release_spillover);
    rack.set_bbus_grit_lanes(project.instruments.bbus.grit_lanes());
    rack.set_otis_warm_tables(project.instruments.otis.warm_tables);
    rack.set_alias_grit_lanes(project.instruments.oversample.grit_lanes());
    project.instruments.cz.apply(&mut rack);
    project.instruments.opm.apply(&mut rack);
    project.instruments.esq1.apply(&mut rack);
    project.instruments.jungle.apply(&mut rack);
    project.instruments.splice.apply(&mut rack);
    project.instruments.perc.apply(&mut rack);
    rack.set_routing(project.instruments.routing);
    rack.reset_voices();
    rack.set_bender_params(project.bender_params);
    rack.set_echo_params(project.instruments.echo);
    rack.set_tempo(project.bpm);
    rack.set_kit_controls(project.instruments.kit.params, project.instruments.kit.lanes);
    rack.set_delay_mode(project.delay_mode);
    rack.reset_master(project.master_send);
    let tails = (project.instruments.release_spillover != 0)
        .then(|| std::cell::RefCell::new(crate::init_box(leviathan_dsp::ReleaseTails::init)));
    let splice_host = project.instruments.splice.any_enabled().then(|| crate::splice_ui::SpliceHost::new(plan.settings.sample_rate as f32));
    let graph = project.instruments.patch_studio.to_graph();
    let mut probes = probes.map(|request| OfflineProbes::new(request, &graph, plan.settings.sample_rate)).transpose()?;
    rack.enable_mix_taps(probes.is_some() || plan.settings.stems);
    let patch_host = if graph.is_empty() { None } else {
        let host = crate::patch_host::PatchHostBox::new(plan.settings.sample_rate as f32);
        host.set_graph(&graph).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput,
            format!("Modular graph not runnable: {}", crate::patch_studio_ui::describe_runtime_error(&graph, &error))))?;
        for (node, stage) in plugins { host.install_plugin(node, stage); }
        Some(host)
    };
    // Memory contents are session-only: offline rendering rebuilds them from
    // the saved capture routes while the selected song/pattern is replayed.
    let droid_memory = crate::droid_memory_host::MemoryHost::new(plan.settings.sample_rate as f32);
    droid_memory.set_settings(project.instruments.droid_memory.runtime());
    let cz5000 = crate::cz5000_ui::new_lane_state(plan.settings.sample_rate as f32);
    project.instruments.cz.apply_extensions(&cz5000);
    let ion = crate::ion_host::IonLaneHost::new(plan.settings.sample_rate as f32);
    project.instruments.ion.apply(&ion);
    let convolution = project.instruments.impulse.as_deref()
        .filter(|_| project.lane_mix.mix_buses.enabled)
        .map(|ir| {
            let mut host = crate::convolution::Return::new(plan.settings.sample_rate);
            host.install(crate::convolution::prepare(Some(ir), plan.settings.sample_rate));
            host
        });
    let samples = CaptureSamples {
        convolution: convolution.as_ref().and_then(crate::convolution::Return::host),
        cz5000: Some(&cz5000),
        ion: Some(&ion),
        droid_memory: Some(&droid_memory),
        splice_storage: splice_host.as_ref().map(|host| host as &dyn leviathan_dsp::splice_insert::LaneSpliceStorage),
        patch_host: patch_host.as_ref().map(|host| host as &dyn leviathan_dsp::patchbay::PatchHost),
        kit: Some(&project.instruments.kit),
        extended_sampler: project.instruments.active_extended_sampler().map(|sampler| sampler as _),
        sampler_window: project.instruments.sampler_window,
        release_tails: tails.as_ref().map(|pool| pool as &dyn leviathan_dsp::TailStorage),
        current: project
            .instruments
            .take
            .as_deref()
            .map(crate::capture::Take::sample),
        ..CaptureSamples::default()
    };
    let mut shader = project.instruments.shader_bus.replay(plan.target);
    let ppqn = player.evaluator.config.ppqn;

    let mut echo_storage = if project.instruments.echo.echo_mix > 0.0 {
        vec![[0.0; 2]; echo::capacity(plan.settings.sample_rate as f32)]
    } else {
        Vec::new()
    };
    let mut stems = [[0.0; 2]; NUM_LANES];
    let mut stem_delays: Option<Box<[StereoDelay; NUM_LANES]>> = plan.settings.stems.then(|| {
        let mut delays = Box::<[StereoDelay]>::new_uninit_slice(NUM_LANES);
        for slot in &mut delays {
            StereoDelay::init(slot, plan.settings.sample_rate as f32).set_mode(project.delay_mode);
        }
        // SAFETY: every delay in the allocation was initialized.
        let delays = unsafe { delays.assume_init() };
        delays.try_into().ok().unwrap()
    });
    use leviathan_core::morph_compiled::{CompiledMorph, MorphInput, MorphLookup};
    let mut snapshots = Box::new(project.instruments.performance_morph.to_bank());
    let live_pair = [snapshots.active_a, snapshots.active_b];
    let mut morph_bank = Box::new(CompiledMorph::new(&snapshots));
    let base_morph = project.instruments.performance_morph.live_morph.clamp(0.0, 1.0);
    let mut smooth = base_morph;
    let mut playing_motion = false;
    let rate = crate::gestures::rate(plan.settings.sample_rate as f32);
    let mut pattern_start = 0.0;
    let mut pattern_duration = 0.0;
    let mut node_frames: NodeFrames = [(0, [0.0; 2]); leviathan_dsp::patchbay::MAX_PATCH_NODES];
    for frame in 0..plan.frames {
        if frame % leviathan_plugins::BLOCK as u32 == 0 {
            check_plugins(patch_host.as_ref())?;
        }
        if frame == plan.music_frames {
            player.evaluator.playing = false;
        }
        let (cv, retrigger, _, motion) = crate::gestures::step(
            &mut player, &project.patterns, &project.instruments.gestures,
        );
        let state = crate::gestures::State::resolve(motion, base_morph, live_pair, project.lane_mix.audible_mask(), false);
        rack.set_lane_audible_mask(!state.muted);
        #[cfg(target_os="linux")]
        if let Some(sc) = &mut sc { sc.feed(&mut rack)?; }
        crate::gestures::pair(&mut snapshots, &mut morph_bank, state.pair);
        let morph_active = morph_bank.has_active_targets();
        if retrigger && motion.is_some() && !playing_motion { smooth = state.morph; }
        playing_motion = motion.is_some();
        crate::gestures::slew(&mut smooth, state.morph, rate);
        let return_frame = shader.step(&cv, ppqn);
        let clip_frame = clips.as_ref().map(|clips| clip_player.step(clips, &cv, true));
        let samples = CaptureSamples {
            clip_lanes: clip_frame.as_ref(),
            ot2_frame: return_frame.address,
            shader_return: return_frame.patch_word(),
            ..samples
        };
        if retrigger {
            rack.retrigger_gates();
        }
        let resolved_morph = || project.instruments.shader_bus.mapping.blend(
            leviathan_dsp::control::resolve_morph_value(smooth, &cv.controls),
            return_frame.address.map(|(_, word)| word),
        );
        let morph_arg: MorphInput<'_> = morph_active.then(|| {
            let eff_m = resolved_morph();
            (&*morph_bank as &dyn MorphLookup, eff_m)
        });
        let ((left, right), wet) = if let Some(delays) = &mut stem_delays {
            rack.render_session_with_echo_stems_and_morph(
                &cv,
                &samples,
                &mut stems,
                delays,
                &mut echo_storage,
                morph_arg,
            )
        } else {
            (
                rack.render_session_with_echo_and_morph(
                    &cv,
                    &samples,
                    None,
                    &mut echo_storage,
                    morph_arg,
                )
                .0,
                [0.0; 2],
            )
        };
        let mut master = [left, right];
        let mut wet = wet;
        let mut buses = [[0.; 2]; BUS_FILES.len()];
        if plan.settings.stems && project.lane_mix.mix_buses.enabled {
            let (direct, outputs) = rack.bus_outputs();
            buses[0] = direct;
            buses[1..6].copy_from_slice(&outputs[..5]);
            buses[6] = outputs[leviathan_dsp::buses::IR];
        }
        let mut taps = rack.mix_taps();
        let mut aux = taps.as_ref().map_or([0.0; 2], |taps| taps.aux_return);
        if let Some(gain) = plan.end_fade_gain(frame) {
            // One post-render gain preserves the stereo image and keeps every
            // audio file aligned. Digital ByteBus data/clock/reset bypass it.
            master = master.map(|sample| sample * gain);
            for stem in &mut stems {
                *stem = stem.map(|sample| sample * gain);
            }
            for bus in &mut buses { *bus = bus.map(|v| v * gain); }
            wet = wet.map(|sample| sample * gain);
            aux = aux.map(|sample| sample * gain);
            if let Some(taps) = &mut taps {
                taps.master = master;
                taps.aux_return = aux;
                taps.fx_return = taps.fx_return.map(|sample| sample * gain);
                for lane in &mut taps.lanes { *lane = lane.map(|sample| sample * gain); }
            }
        }
        if let (Some(probes), Some(taps)) = (&mut probes, taps) {
            let song = player.status();
            if retrigger {
                pattern_start += pattern_duration;
                pattern_duration = project.patterns[song.pattern].duration_beats();
            }
            let count = patch_host.as_ref().map_or(0, |host| host.probe_frames(&mut node_frames));
            let nodes = &mut node_frames[..count];
            if let Some(gain) = plan.end_fade_gain(frame) {
                for (_, pair) in &mut *nodes { *pair = pair.map(|sample| sample * gain); }
            }
            probes.push(ProbePosition {
                song, local_beat: cv.beat - pattern_start,
                pattern_started: retrigger, in_tail: frame >= plan.music_frames,
            }, taps, nodes)?;
        }
        #[cfg(not(target_os="android"))]
        if let Some(output) = movie.as_mut() {
            let m = resolved_morph();
            output.sample(frame, cv, master, &rack, patch_host.as_ref(), &morph_bank, m, return_frame.address.map(|(_, word)| word))?;
        }
        write(master, &stems, wet, aux, &buses, return_frame)?;
        if frame & 1023 == 1023 {
            progress.store(frame + 1, Ordering::Relaxed);
        }
    }
    check_plugins(patch_host.as_ref())?;
    if let Some(probes) = probes { probes.finish(project.instruments.mixer_eq)?; }
    progress.store(plan.frames, Ordering::Relaxed);
    Ok(())
}

fn check_plugins(host: Option<&crate::patch_host::PatchHostBox>) -> io::Result<()> {
    if let Some(id) = host.and_then(crate::patch_host::PatchHostBox::failed_plugin) {
        return Err(io::Error::other(format!("Plugin #{id} failed while processing audio. Export stopped.")));
    }
    Ok(())
}

#[cfg(test)]
fn write_outputs(
    project: &Project,
    fill: bool,
    plan: RenderPlan,
    destination: &Path,
    progress: &AtomicU32,
) -> io::Result<()> {
    write_outputs_observed(project, fill, plan, destination, progress, None, Output::Wav, Vec::new())
}

fn write_outputs_observed(
    project: &Project, fill: bool, plan: RenderPlan, destination: &Path, progress: &AtomicU32,
    probes: Option<ProbeRequest>, output: Output, plugins: crate::plugin_ui::Stages,
) -> io::Result<()> {
    let av = output != Output::Wav;
    #[cfg(not(target_os = "android"))]
    let release = output == Output::Release;
    #[cfg(target_os = "android")]
    let release = false;
    if plan.settings.uses_folder() || release {
        require_new_folder(destination)?;
    }
    let stage = StagingDirectory::new(destination)?;
    #[cfg(not(target_os = "android"))]
    let movie_path = if release { stage.path.join("master.mp4") } else { destination.to_path_buf() };
    #[cfg(not(target_os = "android"))]
    let mut movie = if av {
        Some(crate::gpu_view::movie::Movie::new(project, plan.settings.sample_rate, &movie_path)?)
    } else { None };
    let create_writer = |name: &str| {
        let file = File::create(stage.path.join(name))?;
        StereoWav::new(
            BufWriter::new(file),
            plan.settings.encoding,
            plan.settings.sample_rate,
            plan.frames,
        )
    };
    let mastering = project.instruments.mastering.as_deref().filter(|_| av || !plan.settings.stems);
    let master_path = stage.path.join("master.wav");
    let mut master_writer = if mastering.is_none() { Some(create_writer("master.wav")?) } else { None };
    let mut lane_writers = Vec::new();
    let mut bender_writer = None;
    let mut fx_writer = None;
    let mut bus_writers = Vec::new();
    let buses = &project.lane_mix.mix_buses;
    if plan.settings.stems && buses.enabled {
        for (i, name) in BUS_FILES.iter().enumerate() {
            if i == 6 && project.instruments.impulse.is_none() { continue; }
            if i == 0 || i >= 5 || buses.strips[i-1].print_stem {
                bus_writers.push((i, create_writer(name)?));
            }
        }
    }
    let mut aux_writer = None;
    if plan.settings.stems {
        fx_writer = Some(create_writer("fx_return.wav")?);
        aux_writer = Some(create_writer("aux_return.wav")?);
        for (lane, patch) in project.lane_patches.iter().enumerate() {
            lane_writers.push(create_writer(&project_stem_filename(project, lane, patch))?);
        }
        if !buses.enabled && project.lane_mix.channels.iter().any(|channel| channel.0.fx_send > 0.0) {
            bender_writer = Some(create_writer(BENDER_STEM_NAME)?);
        }
    }
    let mut shader_cv_writer = if plan.settings.shader_cv {
        let file = File::create(stage.path.join(SHADER_CV_NAME))?;
        Some(WavWriter::<_, CV_CHANNELS>::new(
            BufWriter::new(file),
            WavEncoding::Float32,
            plan.settings.sample_rate,
            plan.frames,
        )?)
    } else {
        None
    };
    let render = |mut mix: Option<&mut crate::mastering::Mix>| {
        render_observed(project, fill, plan, progress, probes, #[cfg(not(target_os="android"))] movie.as_mut(), plugins, |master, stems, wet, aux, frames, return_frame| {
            for (index, writer) in &mut bus_writers {
                writer.write_frame(frames[*index])?;
            }
            if let Some(mix) = &mut mix {
                mix.write_frame(master)?;
            }
            if let Some(writer) = &mut master_writer {
                writer.write_frame(master)?;
            }
            for (writer, &stem) in lane_writers.iter_mut().zip(stems) {
                writer.write_frame(stem)?;
            }
            if let Some(writer) = &mut bender_writer {
                writer.write_frame(wet)?;
            }
            if let Some(writer) = &mut fx_writer { writer.write_frame(wet)?; }
            if let Some(writer) = &mut aux_writer { writer.write_frame(aux)?; }
            if let Some(writer) = &mut shader_cv_writer {
                writer.write_frame(return_frame.cv_samples())?;
            }
            Ok(())
        })
    };
    if let Some(spec) = mastering {
        crate::mastering::render_project(spec, plan.settings.sample_rate, plan.frames,
            plan.settings.encoding, &master_path, |mix| render(Some(mix)))?;
        fs::OpenOptions::new().write(true).open(&master_path)?.sync_all()?;
    } else {
        render(None)?;
    }
    for (_, writer) in bus_writers {
        writer.finish()?.get_ref().sync_all()?;
    }
    for writer in master_writer.into_iter().chain(lane_writers).chain(bender_writer).chain(fx_writer).chain(aux_writer) {
        writer.finish()?.get_ref().sync_all()?;
    }
    if let Some(writer) = shader_cv_writer {
        writer.finish()?.get_ref().sync_all()?;
    }
    if plan.settings.stems {
        let lanes: Vec<_> = project.lane_patches.iter().enumerate()
            .map(|(lane, patch)| project_stem_filename(project, lane, patch)).collect();
        let export_fade_seconds = if project.instruments.clip_lanes.is_some() {
            f64::from(plan.end_fade_frames) / f64::from(plan.settings.sample_rate)
        } else {
            plan.settings.end_fade_seconds
        };
        let mut manifest = serde_json::json!({
            "schema_version": 1, "master": "master.wav", "lanes": lanes,
            "fx_return": "fx_return.wav", "aux_return": "aux_return.wav",
            "fx_alias_if_present": BENDER_STEM_NAME,
            "master_processing": {
                "master_send": project.master_send,
                "delay_mode": format!("{:?}", project.delay_mode),
                "echo_mix": project.instruments.echo.echo_mix,
                "bend_space_mix": project.instruments.echo.space_mix,
                "master_eq_enabled": project.instruments.mixer_eq.master.enabled,
                "master_drive_enabled": project.instruments.mixer_drive.master.mix > 0.0,
                "dc_blocker": true, "stereo_limiter": true,
                "export_fade_seconds": export_fade_seconds,
            },
            "summing": [
                "Lane files are post-fader and include each lane's independently rendered delay contribution, including the master send.",
                "The actual delay is shared; its fixed-point rounding and saturation can differ from independent lane delays.",
                "FX return contains the shared echo/BEND return. If bend.wav exists it is the same signal.",
                "AUX is the Patch Studio return after AUX gain and before the master bus.",
                "The master applies its optional EQ, DC blocker and stereo limiter to the sum. Integer PCM encoding can introduce further differences."
            ],
        });
        if buses.enabled {
            manifest["schema_version"] = 2.into();
            manifest["mix_buses"] = serde_json::json!({
                "routes": buses.routes,
                "direct": BUS_FILES[0],
                "groups": std::array::from_fn::<_, 4, _>(|i| buses.strips[i].print_stem.then_some(BUS_FILES[i+1])),
                "delay_return": BUS_FILES[5],
            });
            manifest["summing"] = serde_json::json!([
                "Routes 0 = direct, 1–4 = A–D. Lane files are dry post-fader sources before group processing.",
                "Sum direct, all four post-insert groups, delay_return, fx_return and aux_return once. Do not add lane files.",
                "Null groups were omitted by request. Master processing and output encoding can change the sum."
            ]);
            if project.instruments.impulse.is_some() {
                manifest["schema_version"] = 3.into();
                manifest["mix_buses"]["convolution_return"] = BUS_FILES[6].into();
                manifest["mix_buses"]["convolution_latency_frames"] = leviathan_dsp::convolution::BLOCK.into();
                manifest["summing"][1] = "Sum direct, all four groups, delay_return, fx_return, convolution_return and aux_return once. Leave out lane files.".into();
            }
        }
        if release {
            manifest["master_processing"]["project_mastering"] = mastering.is_some().into();
            manifest["summing"].as_array_mut().unwrap().push("Release mastering is applied to the stereo master only. Stems are pre-mastering.".into());
        }
        let mut writer = BufWriter::new(File::create(stage.path.join("stems.json"))?);
        serde_json::to_writer_pretty(&mut writer, &manifest)?;
        std::io::Write::flush(&mut writer)?;
    }
    #[cfg(not(target_os = "android"))]
    if let Some(movie) = movie {
        movie.finish(&movie_path, plan.frames, &master_path)?;
        if !release { return Ok(()); }
        let status = std::process::Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"]).arg(&master_path)
            .args(["-c:a", "flac"]).arg(stage.path.join("master.flac")).status()?;
        if !status.success() { return Err(io::Error::other("FFmpeg FLAC encode failed")); }
    }
    if plan.settings.uses_folder() || release {
        stage.publish(destination)?;
    } else {
        fs::rename(stage.path.join("master.wav"), destination)?;
    }
    Ok(())
}

/// A private output directory for Android's provider-based export.
#[cfg(any(target_os = "android", test))]
pub(crate) struct MobileStage {
    path: PathBuf,
    bundle: bool,
}

#[cfg(any(target_os = "android", test))]
impl MobileStage {
    pub(crate) fn new(root: &Path, bundle: bool) -> io::Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{Duration, SystemTime};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(root)?;
        // Process death can strand a render. Only prune our private, old staging directories.
        for entry in fs::read_dir(root)?.flatten() {
            if entry.file_name().to_string_lossy().starts_with("export-")
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry.metadata().and_then(|meta| meta.modified()).is_ok_and(|time|
                    SystemTime::now().duration_since(time).is_ok_and(|age| age > Duration::from_secs(86_400)))
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("export-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path, bundle }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    pub(crate) fn destination(&self) -> PathBuf {
        // For a bundle the renderer creates this as a directory, not a file.
        self.path.join("mix.wav")
    }

    pub(crate) fn root(&self) -> &Path {
        &self.path
    }

    pub(crate) fn is_bundle(&self) -> bool {
        self.bundle
    }
}

#[cfg(any(target_os = "android", test))]
impl Drop for MobileStage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn is_empty_dir(path: &Path) -> io::Result<bool> {
    if !path.is_dir() {
        return Ok(false);
    }
    Ok(fs::read_dir(path)?.next().is_none())
}

fn require_new_folder(path: &Path) -> io::Result<()> {
    if path.try_exists()? && !is_empty_dir(path)? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Choose a new or empty folder for multiple WAV files",
        ));
    }
    Ok(())
}

// Staging beside the destination keeps the final rename on the same filesystem.
pub(crate) struct StagingDirectory {
    pub(crate) path: PathBuf,
}

impl StagingDirectory {
    pub(crate) fn new(destination: &Path) -> io::Result<Self> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let parent = destination.parent().unwrap_or_else(|| Path::new("."));
        loop {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".leviathan-export-{}-{id}.tmp", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn publish(mut self, destination: &Path) -> io::Result<()> {
        require_new_folder(destination)?;
        if destination.is_dir() {
            // Atomic empty-directory check: remove_dir fails if any entry appeared.
            fs::remove_dir(destination)?;
        }
        fs::rename(&self.path, destination)?;
        self.path.clear();
        Ok(())
    }
}

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lane_mix::LaneMix;
    use crate::wav::decode_wav_bytes;
    use leviathan_core::{NoteCell, Pattern, PatternChain, PlaybackRate};
    use leviathan_dsp::{default_lane_patches, MachineKind};

    #[test]
    fn plugin_failure_in_final_block_aborts_render() {
        thread::Builder::new().stack_size(32 * 1024 * 1024).spawn(|| {
            let mut song = project();
            let mut graph = leviathan_dsp::patchbay::PatchGraph::default();
            graph.node_count = 1;
            graph.nodes[0].id = 7;
            graph.nodes[0].module = leviathan_dsp::patchbay::PatchModule::Plugin;
            song.instruments.patch_studio = crate::patch_studio_ui::PatchSettings::from_graph(&graph, Default::default());
            let mut plan = RenderPlan::new(&song, ExportSettings::default()).unwrap();
            plan.frames = leviathan_plugins::BLOCK as u32;
            let (_plugin, stage) = leviathan_plugins::load_test_gain(Some(&(-1.0_f64).to_le_bytes()));
            let result = render_observed(&song, false, plan, &AtomicU32::new(0), None,
                #[cfg(not(target_os="android"))] None, vec![(7, Box::new(stage))], |_, _, _, _, _, _| Ok(()));
            assert!(result.unwrap_err().to_string().contains("Plugin #7 failed"));
        }).unwrap().join().unwrap();
    }

    fn project() -> Project {
        let mut pattern = Pattern {
            length: 1,
            rate: PlaybackRate::EightX,
            ..Pattern::default()
        };
        for lane in [0, 1, 5] {
            pattern.lanes[lane][0] = NoteCell {
                active: true,
                midi: 48 + lane as u8 * 3,
                velocity: 110,
                ..NoteCell::default()
            };
        }
        let second = Pattern {
            rate: PlaybackRate::FourX,
            ..pattern.clone()
        };
        let mut chain = PatternChain::default();
        chain.push(0);
        chain.push(1);
        Project {
            bpm: 120.0,
            master_send: 0.3,
            delay_mode: Default::default(),
            bender_params: Default::default(),
            lane_patches: default_lane_patches(),
            lane_mix: LaneMix::default(),
            patterns: vec![pattern, second],
            selected_pattern: 0,
            chain,
            samples: core::array::from_fn(|_| None),
            sample_regions: Default::default(),
            custom_shader: None,
            voice_calibration: false,
            instruments: Default::default(),
        }
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn movie_rejects_folder_modes_live_return_and_existing_files() {
        let temp = StagingDirectory::new(&std::env::temp_dir().join("av-reject")).unwrap();
        let destination = temp.path.join("keep.mp4");
        fs::write(&destination, b"original").unwrap();
        let request = || ExportRequest { settings: Default::default(), destination: destination.clone() };
        let mut folder = request();
        folder.settings.stems = true;
        assert!(ExportJob::movie(project(), false, folder).is_err());
        let mut live = project();
        live.instruments.optical_reader.enabled = true;
        assert!(ExportJob::movie(live, false, request()).is_err());
        let result = ExportJob::movie(project(), false, request()).unwrap().finish();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(destination).unwrap(), b"original");
        assert_eq!(fs::read_dir(&temp.path).unwrap().count(), 1);
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    #[ignore = "needs a wgpu adapter and FFmpeg with libx264 and AAC"]
    fn movie_replays_chain_graph_and_release_tail() {
        let temp = StagingDirectory::new(&std::env::temp_dir().join("av-chain")).unwrap();
        let settings = ExportSettings {
            source: ExportSource::Chain, loops: 2, tail_seconds: 0.1, sample_rate: 44100,
            end_fade_seconds: 0.05, ..Default::default()
        };
        let fixture = || {
            let mut p = project();
            p.instruments.audio_reactive = true;
            p.instruments.visual_graph = Some(Default::default());
            p
        };
        let frames = RenderPlan::new(&fixture(), settings).unwrap().frames;
        let mut hashes = Vec::new();
        for name in ["first.mp4", "second.mp4"] {
            let destination = temp.path.join(name);
            let job = ExportJob::movie(fixture(), false, ExportRequest { settings, destination }).unwrap();
            let output = job.finish().unwrap();
            let decode = |stream: &str| {
                let result = std::process::Command::new("ffmpeg").args(["-v","error","-i"])
                    .arg(&output).args(["-map",stream,"-f","framemd5","-"]).output().unwrap();
                assert!(result.status.success());
                String::from_utf8(result.stdout).unwrap()
            };
            let video = decode("0:v");
            let audio = decode("0:a");
            let count = |s: &str| s.lines().filter(|l| !l.starts_with('#')).count();
            assert_eq!(count(&video) as u64, (u64::from(frames)*60).div_ceil(44100));
            assert!(count(&audio) > 0);
            hashes.push((video,audio));
        }
        assert_eq!(hashes[0],hashes[1]);
        assert_eq!(fs::read_dir(&temp.path).unwrap().count(), 2);
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    #[ignore = "requires wgpu and FFmpeg with FLAC, libx264 and AAC"]
    fn movie_release_uses_project_master_even_with_stems() {
        let temp = StagingDirectory::new(&std::env::temp_dir().join("release-test")).unwrap();
        let settings = ExportSettings { tail_seconds: 0.2, encoding: WavEncoding::Pcm24, ..Default::default() };
        let fixture = || {
            let mut p = project();
            p.instruments.mastering = Some(Box::new(serde_json::from_str(
                r#"{"trim":{"enabled":true,"gain_db":-8.0}}"#).unwrap()));
            p
        };
        let path = temp.path.join("release");
        let request = || ExportRequest { settings: ExportSettings { stems: true, ..settings }, destination: path.clone() };
        ExportJob::release(fixture(), false, request()).unwrap().finish().unwrap();
        assert!(path.join("stems.json").is_file());
        let wav = temp.path.join("reference.wav");
        ExportJob::start(fixture(), false, ExportRequest {settings, destination:wav.clone()}).unwrap().finish().unwrap();
        assert_eq!(fs::read(wav).unwrap(), fs::read(path.join("master.wav")).unwrap());
        let decode = |name: &str| {
            let result = std::process::Command::new("ffmpeg").args(["-v","error","-i"])
                .arg(path.join(name)).args(["-map","0:a","-f","s24le","-"]).output().unwrap();
            assert!(result.status.success());
            assert!(!result.stdout.is_empty());
            result.stdout
        };
        assert_eq!(decode("master.flac"), decode("master.wav"));
        decode("master.mp4");
        assert!(ExportJob::release(fixture(), false, request()).unwrap().finish().is_err());
        assert_eq!(fs::read_dir(&temp.path).unwrap().count(), 2);
    }

    #[test]
    fn chain_fill_example_plays_eight_bars_in_two_entries() {
        let p = crate::project::decode(include_bytes!("../../../examples/chain-fills.leviathan.json")).unwrap();
        assert_eq!(p.chain.as_slice(), &[0, 0]);
        let fills: Vec<_> = p.chain.passes().enumerate()
            .filter_map(|(i, (_, entry, pass))| entry.fills(pass).then_some(i + 1)).collect();
        assert_eq!(fills, vec![4, 6, 8]);
    }

    #[test]
    fn repeated_chain_duration_and_project_round_trip() {
        let mut p = project();
        let entry = leviathan_core::ChainOverrides {
            repeats: 4, fill_every: 2, fill_last: true, transpose: -3, mute_mask: 4, scene: 3, gestures: 0,
            processes: leviathan_core::process::Clips { kinetic: Some(leviathan_core::process::Clip { node: 1, seed: 53, ..Default::default() }), helix: None },
        };
        p.chain.set_entry_overrides(0, entry);
        let bytes = crate::project::encode(p).unwrap();
        let mut doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(doc["chain"][1], 1);
        let p = crate::project::decode(&bytes).unwrap();
        assert_eq!(p.chain.entry_overrides(0), Some(entry));
        let plan = RenderPlan::new(&p, ExportSettings {
            source: ExportSource::Chain, sample_rate: 48000, loops: 2, tail_seconds: 0.,
            ..Default::default()
        }).unwrap();
        // Four 1/32-beat passes and one 1/16-beat pass, twice at 120 BPM.
        assert_eq!(plan.music_frames, 9000);
        for (key, value) in [("repeats", 0), ("repeats", 17), ("fill_every", 5), ("scene", 17)] {
            let old = doc["chain"][0][key].take();
            doc["chain"][0][key] = value.into();
            assert!(crate::project::decode(&serde_json::to_vec(&doc).unwrap()).is_err());
            doc["chain"][0][key] = old;
        }
    }

    #[test]
    #[cfg(not(target_os = "android"))]
    fn disabled_lane_dynamics_preserve_legacy_wav_bytes() {
        let temp = StagingDirectory::new(&std::env::temp_dir().join("leviathan-dynamics-bypass")).unwrap();
        let input = temp.path.join("input.leviathan.json");
        crate::project::save(&input, project()).unwrap();
        let legacy = crate::project::load(&input).unwrap();
        let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&input).unwrap()).unwrap();
        assert!(json.get("lane_dynamics").is_none());
        json["lane_dynamics"] = serde_json::json!([
            {},
            {
                "high_pass": {"enabled": false, "frequency_hz": 150, "slope_db_per_octave": 24},
                "compressor": {"enabled": false, "makeup_db": 12},
                "sidechain_from_lane": 0,
                "width": {"enabled": false, "width_pct": 37, "bass_mono": true}
            },
            {}, {}, {}, {}, {}, {}
        ]);
        fs::write(&input, serde_json::to_vec(&json).unwrap()).unwrap();
        let bypassed = crate::project::load(&input).unwrap();
        assert_eq!(bypassed.lane_mix.lane_dynamics[1].0.high_pass.frequency_hz, 150.0);

        let settings = ExportSettings { tail_seconds: 0.0, ..Default::default() };
        let bounce = |project, name| {
            let wav = temp.path.join(format!("{name}.wav"));
            let probes = temp.path.join(format!("{name}.json"));
            render_with_probes(project, settings, Some(wav.clone()), ProbeRequest {
                path: probes.clone(),
                window: crate::probes::ProbeWindow::Pattern,
            }).unwrap();
            (fs::read(wav).unwrap(), fs::read(probes).unwrap())
        };
        let (legacy_wav, _) = bounce(legacy, "legacy");
        let (bypassed_wav, probes) = bounce(bypassed, "bypassed");
        assert_eq!(legacy_wav, bypassed_wav);
        let report: serde_json::Value = serde_json::from_slice(&probes).unwrap();
        let zero = serde_json::json!({"mean_reduction_db": 0.0, "max_reduction_db": 0.0});
        assert_eq!(report["taps"]["lane2"]["overall"]["gain_reduction"], zero);
        assert_eq!(report["time_series"][0]["taps"]["lane2"]["gain_reduction"], zero);
        assert_eq!(
            report["taps"]["lane2"]["overall"]["compressor_input"],
            serde_json::json!({"peak_dbfs": -180.0, "rms_dbfs": -180.0}),
        );
    }

    #[test]
    #[cfg(not(target_os = "android"))]
    fn clips_key_and_receive_sidechains_in_project_export() {
        let temp = StagingDirectory::new(&std::env::temp_dir().join("leviathan-clip-sidechain")).unwrap();
        let input = temp.path.join("input.leviathan.json");
        let settings = ExportSettings { tail_seconds: 0.0, ..Default::default() };

        let file = File::create(temp.path.join("key.wav")).unwrap();
        let frames = 8_192;
        let mut source = StereoWav::new(file, WavEncoding::Float32, settings.sample_rate, frames).unwrap();
        for _ in 0..frames {
            source.write_frame([0.5, 0.25]).unwrap();
        }
        source.finish().unwrap();

        let mut snapshot = project();
        snapshot.patterns[0].length = 8;
        for pattern in &mut snapshot.patterns {
            pattern.lanes[0][0].midi = 0;
        }
        crate::project::save(&input, snapshot).unwrap();
        let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&input).unwrap()).unwrap();
        json["instruments"]["clip_lanes"] = serde_json::json!({
            "lanes": [{"lane": 0, "clips": [{"path": "key.wav"}]}],
        });
        let bounce = |fixture: &serde_json::Value, name| {
            let probe_path = temp.path.join(format!("{name}.json"));
            fs::write(&input, serde_json::to_vec(fixture).unwrap()).unwrap();
            render_with_probes(crate::project::load(&input).unwrap(), settings, None, ProbeRequest {
                path: probe_path.clone(),
                window: crate::probes::ProbeWindow::Pattern,
            }).unwrap();
            serde_json::from_slice::<serde_json::Value>(&fs::read(probe_path).unwrap()).unwrap()
        };
        let dry = bounce(&json, "dry");
        json["lane_dynamics"] = serde_json::json!([
            {"sidechain_from_lane": 1, "compressor": {
                "threshold_dbfs": -60, "ratio": 4, "knee_db": 0, "attack_ms": 0.1, "sidechain_hpf_hz": 0,
            }},
            {"sidechain_from_lane": 0, "compressor": {
                "threshold_dbfs": -18, "ratio": 4, "knee_db": 0, "attack_ms": 0.1, "sidechain_hpf_hz": 0,
            }},
            {}, {}, {}, {}, {}, {}
        ]);
        let report = bounce(&json, "sidechained");
        for (lane, source) in [("lane1", "instrument"), ("lane2", "clip")] {
            let dry_db = dry["taps"][lane]["overall"]["rms_dbfs"][0].as_f64().unwrap();
            let wet_db = report["taps"][lane]["overall"]["rms_dbfs"][0].as_f64().unwrap();
            let drop_db = dry_db - wet_db;
            println!("{source} sidechain reduced {lane} RMS by {drop_db:.2} dB");
            assert!(drop_db >= 3.0 && wet_db > -180.0, "{source} sidechain: {dry_db:.2} to {wet_db:.2} dBFS");
        }
        let clip = &report["taps"]["lane1"]["overall"];
        let synth = &report["taps"]["lane2"]["overall"];
        assert!(clip["gain_reduction"]["max_reduction_db"].as_f64().unwrap() > 3.0);
        assert!(synth["gain_reduction"]["max_reduction_db"].as_f64().unwrap() > 8.9);
        let measured = &synth["compressor_input"];
        assert!((measured["peak_dbfs"].as_f64().unwrap() + 6.0206).abs() < 0.001);
        assert!((-7.0..-6.0206).contains(&measured["rms_dbfs"].as_f64().unwrap()));
        assert_eq!(report["time_series"][0]["taps"]["lane2"]["compressor_input"], *measured);
    }

    fn wav_payload(bytes: &[u8]) -> &[u8] {
        let mut cursor = 12;
        while cursor + 8 <= bytes.len() {
            let length = u32::from_le_bytes(bytes[cursor + 4..cursor + 8].try_into().unwrap()) as usize;
            if &bytes[cursor..cursor + 4] == b"data" {
                return &bytes[cursor + 8..cursor + 8 + length];
            }
            cursor += 8 + length + (length & 1);
        }
        panic!("WAV data chunk missing");
    }

    #[test]
    #[cfg(not(target_os = "android"))]
    fn optical_export_is_rejected_before_files_are_written_but_duration_remains_available() {
        let temp = StagingDirectory::new(&std::env::temp_dir().join("leviathan-optical-export")).unwrap();
        for stems in [false, true] {
            let mut snapshot = project();
            snapshot.instruments.optical_reader.enabled = true;
            let settings = ExportSettings { stems, ..Default::default() };
            assert!(estimate_duration_seconds(&snapshot, settings).unwrap() > 0.0);
            let destination = temp.path.join(if stems { "stems" } else { "master.wav" });
            let Err(error) = ExportJob::start(snapshot, false, ExportRequest { settings, destination: destination.clone() })
                else { panic!("live optical export must not silently drop audio"); };
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(error.to_string(), LIVE_OPTICAL_EXPORT_MESSAGE);
            assert!(!destination.exists());
        }
        assert_eq!(fs::read_dir(&temp.path).unwrap().count(), 0, "no staging artifacts");
    }

    #[test]
    fn end_fade_settings_are_bounded_and_do_not_extend_the_file() {
        let snapshot = project();
        assert_eq!(ExportSettings::default().end_fade_seconds, 0.0);
        for invalid_fade in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.1, MAX_END_FADE_SECONDS + 0.1] {
            let settings = ExportSettings { end_fade_seconds: invalid_fade, ..Default::default() };
            assert!(matches!(RenderPlan::new(&snapshot, settings), Err(error)
                if error.kind() == io::ErrorKind::InvalidInput));
        }
        for sample_rate in SAMPLE_RATES {
            let settings = ExportSettings { sample_rate, tail_seconds: 0.125, ..Default::default() };
            let plain = RenderPlan::new(&snapshot, settings).unwrap();
            assert_eq!(plain.end_fade_gain(plain.frames - 1), None);
            let whole = RenderPlan::new(&snapshot, ExportSettings {
                end_fade_seconds: MAX_END_FADE_SECONDS,
                ..settings
            }).unwrap();
            assert_eq!((whole.music_frames, whole.frames), (plain.music_frames, plain.frames));
            assert_eq!(whole.end_fade_frames, whole.frames);
            assert_eq!(whole.end_fade_gain(0), Some(1.0));
            assert_eq!(whole.end_fade_gain(whole.frames - 1), Some(0.0));
            let shortest = RenderPlan::new(&snapshot, ExportSettings {
                end_fade_seconds: 0.1 / f64::from(sample_rate),
                ..settings
            }).unwrap();
            assert_eq!(shortest.frames, plain.frames);
            assert_eq!(shortest.end_fade_gain(shortest.frames - 2), None);
            assert_eq!(shortest.end_fade_gain(shortest.frames - 1), Some(0.0));
        }
    }

    #[test]
    fn end_fade_silences_continuous_modular_audio_and_preserves_stereo_stems_and_cv() {
        thread::Builder::new().stack_size(32 * 1024 * 1024).spawn(|| {
            use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
            use crate::shader_bus::{Take, Target};
            use leviathan_dsp::dual_av_osc::DualAvOscPreset;
            use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchSource};

            let mut snapshot = project();
            snapshot.patterns[0] = Pattern { length: 4, ..Pattern::default() };
            snapshot.master_send = 0.0;
            snapshot.lane_mix.channels[0].0.pan = -0.27;
            snapshot.lane_mix.channels[0].0.delay_send = 0.25;
            snapshot.lane_mix.channels[0].0.fx_send = 0.8;
            let mut graph = PatchGraph { node_count: 1, cable_count: 2, aux_gain: 0.2, ..PatchGraph::default() };
            graph.nodes[0].id = 1;
            graph.nodes[0].module = PatchModule::DualAvOsc {
                params: DualAvOscPreset::ChladniSandLoop.params(),
            };
            graph.cables[0] = PatchCable {
                source: PatchSource::NodeOut { node_id: 1, port: 0 },
                dest: PatchDest::MasterAuxReturn,
            };
            graph.cables[1] = PatchCable {
                source: PatchSource::NodeOut { node_id: 1, port: 0 },
                dest: PatchDest::LaneAudioReturn(0),
            };
            assert!(graph.compile());
            snapshot.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
            snapshot.instruments.shader_bus.route.lane = Some(0);
            snapshot.instruments.shader_bus.take = Some(Take {
                target: Target::Pattern(0), lane: 0, words: vec![0xa5, 0, 0xff, 0xa5],
            });

            let settings = ExportSettings {
                encoding: WavEncoding::Float32, sample_rate: 48_000,
                tail_seconds: 0.125, stems: true, shader_cv: true,
                ..Default::default()
            };
            let plain_plan = RenderPlan::new(&snapshot, settings).unwrap();
            let faded_settings = ExportSettings { end_fade_seconds: 0.3, ..settings };
            let faded_plan = RenderPlan::new(&snapshot, faded_settings).unwrap();
            assert_eq!(plain_plan.music_frames, 24_000);
            assert_eq!(plain_plan.frames, 30_000);
            assert_eq!(faded_plan.frames, plain_plan.frames);
            let temp = StagingDirectory::new(&std::env::temp_dir().join("leviathan-end-fade")).unwrap();
            let plain = temp.path.join("plain");
            let faded = temp.path.join("faded");
            write_outputs(&snapshot, false, plain_plan, &plain, &AtomicU32::new(0)).unwrap();
            write_outputs(&snapshot, false, faded_plan, &faded, &AtomicU32::new(0)).unwrap();

            let mut names = vec!["master.wav".to_string(), BENDER_STEM_NAME.to_string()];
            names.extend(snapshot.lane_patches.iter().enumerate().map(|(lane, patch)| stem_filename(lane, patch)));
            let fade_frames = 14_400usize;
            let fade_start = plain_plan.frames as usize - fade_frames;
            let mut stereo_checks = 0;
            for name in names {
                let before_bytes = fs::read(plain.join(&name)).unwrap();
                let after_bytes = fs::read(faded.join(&name)).unwrap();
                let before = wav_payload(&before_bytes);
                let after = wav_payload(&after_bytes);
                assert_eq!(before.len(), plain_plan.frames as usize * 8, "{name}");
                assert_eq!(after.len(), before.len(), "{name}");
                assert_eq!(&before[..fade_start * 8], &after[..fade_start * 8], "{name}: prefix changed");
                let pair = |frame: &[u8]| -> [f32; 2] {
                    [f32::from_le_bytes(frame[..4].try_into().unwrap()),
                     f32::from_le_bytes(frame[4..].try_into().unwrap())]
                };
                if name == "master.wav" || name == stem_filename(0, &snapshot.lane_patches[0]) {
                    assert!(pair(&before[before.len() - 8..]).iter().any(|v| v.abs() > 1e-4),
                        "{name}: the continuous source must still sound at the unfaded endpoint");
                }
                if name == BENDER_STEM_NAME {
                    assert!(before[plain_plan.music_frames as usize * 8..].chunks_exact(8)
                        .map(pair).any(|frame| frame.iter().any(|v| v.abs() > 1e-6)),
                        "BEND must have a nonzero tail for this check");
                }
                for (index, (a, b)) in before.chunks_exact(8).zip(after.chunks_exact(8)).enumerate() {
                    let a = pair(a);
                    let b = pair(b);
                    let gain = if index < fade_start { 1.0 } else {
                        (plain_plan.frames as usize - 1 - index) as f32 / (fade_frames - 1) as f32
                    };
                    for channel in 0..2 {
                        assert_eq!(b[channel], a[channel] * gain, "{name}: sample {index}, channel {channel}");
                    }
                    if index >= fade_start && a[0].abs() > 0.001 && a[1].abs() > 0.001 {
                        assert!((b[0] * a[1] - b[1] * a[0]).abs() < 2e-7,
                            "{name}: stereo ratio changed at sample {index}");
                        stereo_checks += 1;
                    }
                }
                assert_eq!(pair(&after[after.len() - 8..]), [0.0; 2], "{name}: endpoint must be zero");
            }
            assert!(stereo_checks > 100, "Exercise stereo preservation on audible output");

            let original_cv = fs::read(plain.join(SHADER_CV_NAME)).unwrap();
            let faded_cv = fs::read(faded.join(SHADER_CV_NAME)).unwrap();
            assert_eq!(original_cv, faded_cv, "Digital CV data, clock and reset must remain bit-identical");
            let cv = wav_payload(&faded_cv);
            let final_cv = &cv[cv.len() - CV_CHANNELS * 4..];
            assert_eq!(f32::from_le_bytes(final_cv[..4].try_into().unwrap()), 1.0,
                "The held ByteBus data remains high when audio reaches zero");

            let pcm = temp.path.join("pcm.wav");
            let pcm_plan = RenderPlan::new(&snapshot, ExportSettings {
                encoding: WavEncoding::Pcm16, stems: false, shader_cv: false, ..faded_settings
            }).unwrap();
            write_outputs(&snapshot, false, pcm_plan, &pcm, &AtomicU32::new(0)).unwrap();
            let pcm = fs::read(pcm).unwrap();
            let pcm = wav_payload(&pcm);
            assert_eq!(pcm.len(), plain_plan.frames as usize * 4);
            assert_eq!(&pcm[pcm.len() - 4..], &[0; 4]);
        }).unwrap().join().unwrap();
    }

    #[test]
    fn mobile_export_stages_the_shared_renderer_and_cleans_up() {
        let temp = StagingDirectory::new(&std::env::temp_dir().join("leviathan-mobile-test")).unwrap();
        let single = MobileStage::new(&temp.path, false).unwrap();
        let bundle = MobileStage::new(&temp.path, true).unwrap();
        assert_ne!(single.root(), bundle.root());
        assert!(!single.is_bundle());
        assert!(bundle.is_bundle());
        for stage in [&single, &bundle] {
            ExportJob::start(project(), false, ExportRequest {
                settings: ExportSettings { stems: stage.is_bundle(), ..Default::default() },
                destination: stage.destination(),
            }).unwrap().finish().unwrap();
        }
        assert_eq!(fs::read(single.destination()).unwrap(),
            fs::read(bundle.destination().join("master.wav")).unwrap());
        let root = single.root().to_owned();
        drop(single);
        assert!(!root.exists());
        assert!(bundle.destination().join("master.wav").is_file());
    }

    #[test]
    fn pattern_round_trips_in_both_formats_with_loop_and_tail_frames() {
        let project = project();
        for (encoding, sample_rate, expected_frames) in [
            (WavEncoding::Pcm16, 44_100, 1820),
            (WavEncoding::Float32, 48_000, 1980),
            (WavEncoding::Float32, 96_000, 3960),
        ] {
            let settings = ExportSettings {
                encoding,
                sample_rate,
                loops: 2,
                tail_seconds: 0.01,
                ..ExportSettings::default()
            };
            let plan = RenderPlan::new(&project, settings).unwrap();
            assert_eq!(plan.frames, expected_frames);
            let mut wav = StereoWav::new(Vec::new(), encoding, sample_rate, plan.frames).unwrap();
            let written = AtomicU32::new(0);
            render(&project, false, plan, &written, |master, _, _, _| {
                wav.write_frame(master)
            })
            .unwrap();
            let bytes = wav.finish().unwrap();
            assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 2);
            assert_eq!(
                u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize + 8,
                bytes.len()
            );
            let decoded = decode_wav_bytes("bounce.wav", &bytes).unwrap();
            assert_eq!(decoded.original_frames, expected_frames as usize);
            assert_eq!(decoded.original_sr, sample_rate);
            assert!(decoded.peaks.iter().any(|&peak| peak > 0.01));
            assert_eq!(written.load(Ordering::Relaxed), expected_frames);
        }
    }

    #[test]
    fn shader_cv_bounce_matches_the_rack_bus_at_each_output_rate() {
        use crate::shader_bus::{Take, Target};
        use leviathan_dsp::{ByteBusReceiver, ByteBusSource};

        let temp = StagingDirectory::new(&std::env::temp_dir().join("leviathan-test")).unwrap();
        let mut snapshot = project();
        snapshot.lane_patches[0] = LanePatch::for_machine(MachineKind::OtisTwin);
        snapshot.patterns[0].rate = PlaybackRate::OneX;
        snapshot.patterns[0].length = 4;
        snapshot.patterns[1].rate = PlaybackRate::TwoX;
        snapshot.patterns[1].length = 3;
        let cv_settings = ExportSettings {
            source: ExportSource::Chain,
            shader_cv: true,
            ..Default::default()
        };
        assert!(RenderPlan::new(&snapshot, cv_settings).is_err());
        let patch = &mut snapshot.instruments.shader_bus;
        patch.route.lane = Some(0);
        patch.take = Some(Take {
            target: Target::Chain,
            lane: 0,
            words: vec![256, 0xa5, 0xa5, 0, 256, 0xff, 0x80],
        });
        let wrong_source = ExportSettings {
            source: ExportSource::Pattern,
            ..cv_settings
        };
        assert!(RenderPlan::new(&snapshot, wrong_source).is_err());

        for rate in SAMPLE_RATES {
            let settings = ExportSettings {
                sample_rate: rate,
                loops: 2,
                tail_seconds: 0.005,
                ..cv_settings
            };
            let plan = RenderPlan::new(&snapshot, settings).unwrap();
            let bundle = temp.path.join(format!("cv-{rate}"));
            write_outputs(&snapshot, false, plan, &bundle, &AtomicU32::new(0)).unwrap();
            let plain = temp.path.join(format!("master-{rate}.wav"));
            let plain_settings = ExportSettings { shader_cv: false, ..settings };
            let plain_plan = RenderPlan::new(&snapshot, plain_settings).unwrap();
            write_outputs(&snapshot, false, plain_plan, &plain, &AtomicU32::new(0)).unwrap();
            assert_eq!(
                fs::read(bundle.join("master.wav")).unwrap(),
                fs::read(plain).unwrap()
            );
            assert_eq!(fs::read_dir(&bundle).unwrap().count(), 2);

            let bytes = fs::read(bundle.join(SHADER_CV_NAME)).unwrap();
            assert_eq!(&bytes[0..4], b"RIFF");
            assert_eq!(&bytes[8..16], b"WAVEfmt ");
            let read_u32 = |at| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            let read_u16 = |at| u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap());
            assert_eq!(read_u32(4) as usize + 8, bytes.len());
            assert_eq!(read_u32(16), 40);
            assert_eq!(read_u16(20), 0xfffe);
            assert_eq!(read_u16(22), 10);
            assert_eq!(read_u32(24), rate);
            assert_eq!(read_u16(32), 40);
            assert_eq!(read_u16(34), 32);
            assert_eq!(read_u32(40), 0);
            assert_eq!(read_u32(44), 3);
            assert_eq!(&bytes[60..64], b"fact");
            assert_eq!(read_u32(68), plan.frames);
            assert_eq!(&bytes[72..76], b"data");
            assert_eq!(read_u32(76), plan.frames * 40);
            assert_eq!(bytes.len() - 80, plan.frames as usize * 40);

            // The loop wraps at 5.5 pulses. Keep the clock continuous and
            // carry the last word through the tail with the clock stopped.
            let mut receiver = ByteBusReceiver::default();
            let words = [
                None, Some(0xa5), Some(0xa5), Some(0), None, Some(0xff),
                Some(0x80), Some(0x80), Some(0x80), Some(0x80), Some(0x80),
            ];
            let mut pulse = 0;
            let mut expected = None;
            for (sample, frame) in bytes[80..].chunks_exact(40).enumerate() {
                let channels: [f32; 10] = std::array::from_fn(|index| {
                    f32::from_le_bytes(frame[index * 4..index * 4 + 4].try_into().unwrap())
                });
                let mut clock = false;
                let mut reset = false;
                if pulse < words.len() && sample == (pulse * rate as usize).div_ceil(8) {
                    expected = words[pulse];
                    clock = expected.is_some();
                    reset = pulse == 0 || pulse == 4;
                    pulse += 1;
                }
                let bits = expected.unwrap_or(0);
                for (bit, &value) in channels[..8].iter().enumerate() {
                    assert_eq!(value, f32::from((bits >> bit) & 1), "{rate} Hz bit {bit} at {sample}");
                }
                assert_eq!(channels[8], if clock { 1.0 } else { 0.0 }, "{rate} Hz clock at {sample}");
                assert_eq!(channels[9], if reset { 1.0 } else { 0.0 }, "{rate} Hz reset at {sample}");
                if reset {
                    let _ = receiver.step(ByteBusSource::Standalone, &[0.0; 9]);
                }
                let volts = std::array::from_fn(|index| channels[index] * 10.0);
                assert_eq!(receiver.step(ByteBusSource::Clocked, &volts), expected);
            }
            assert_eq!(pulse, words.len());
        }
    }

    #[test]
    fn chain_exports_aligned_stems_and_the_same_master_on_the_worker() {
        let temp = StagingDirectory::new(&std::env::temp_dir().join("leviathan-test")).unwrap();
        let stems = temp.path.join("stems");
        let mut snapshot = project();
        snapshot.lane_mix = LaneMix {
            mute_mask: 1 << 1,
            solo_mask: (1 << 0) | (1 << 1),
            ..LaneMix::default()
        };
        let settings = ExportSettings {
            source: ExportSource::Chain,
            stems: true,
            loops: 2,
            tail_seconds: 0.01,
            ..ExportSettings::default()
        };
        let request = ExportRequest {
            settings,
            destination: stems.clone(),
        };
        assert_eq!(
            ExportJob::start(snapshot, false, request)
                .unwrap()
                .finish()
                .unwrap(),
            stems
        );
        assert_eq!(fs::read_dir(&stems).unwrap().count(), NUM_LANES + 4);
        for name in ["fx_return.wav", "aux_return.wav", "stems.json"] {
            assert!(stems.join(name).is_file(), "missing {name}");
        }
    for (lane, name) in ["0-kick.wav", "1-fm4.wav", "2-sub.wav", "3-air.wav", "4-smpl.wav", "5-acid.wav"].iter().enumerate() {
            let bytes = fs::read(stems.join(name)).unwrap();
            let decoded = decode_wav_bytes(name, &bytes).unwrap();
            assert_eq!(decoded.original_frames, 4980);
            assert_eq!(decoded.original_sr, 48_000);
            if lane == 0 {
                assert!(decoded.peaks.iter().any(|&peak| peak > 0.01));
            } else {
                assert!(decoded.peaks.iter().all(|&peak| peak == 0.0));
            }
        }
        let master = fs::read(stems.join("master.wav")).unwrap();
        let mut snapshot = project();
        snapshot.lane_mix = LaneMix {
            mute_mask: 1 << 1,
            solo_mask: (1 << 0) | (1 << 1),
            ..LaneMix::default()
        };
        let file = temp.path.join("mix.wav");
        fs::write(&file, b"previous bounce").unwrap();
        let plan = RenderPlan::new(
            &snapshot,
            ExportSettings {
                stems: false,
                ..settings
            },
        )
        .unwrap();
        write_outputs(&snapshot, false, plan, &file, &AtomicU32::new(0)).unwrap();
        assert_eq!(fs::read(file).unwrap(), master);
        let plan = RenderPlan::new(&snapshot, settings).unwrap();
        assert_eq!(
            write_outputs(&snapshot, false, plan, &stems, &AtomicU32::new(0))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(stems.join("master.wav")).unwrap(), master);

        // Pre-created empty directories are accepted cleanly for scripted stem exports.
        let empty_dir = temp.path.join("empty-stems");
        fs::create_dir(&empty_dir).unwrap();
        let plan = RenderPlan::new(&snapshot, settings).unwrap();
        write_outputs(&snapshot, false, plan, &empty_dir, &AtomicU32::new(0)).unwrap();
        assert_eq!(fs::read(empty_dir.join("master.wav")).unwrap(), master);
    }
    #[test]
    fn stem_export_respects_dynamic_lane_patches_and_slug_names() {
        let temp =
            StagingDirectory::new(&std::env::temp_dir().join("leviathan-test-patches")).unwrap();
        let stems = temp.path.join("stems");
        let mut snapshot = project();
        snapshot.lane_patches[0].machine = MachineKind::FourOpFm;
        snapshot.lane_patches[0].params[1] = 0.05;
        snapshot.lane_patches[1].machine = MachineKind::FourOpFm;
        snapshot.lane_patches[1].params[1] = 0.95;
        snapshot.lane_patches[2].machine = MachineKind::ChordStab;

        let request = ExportRequest {
            settings: ExportSettings {
                stems: true,
                ..ExportSettings::default()
            },
            destination: stems.clone(),
        };

        ExportJob::start(snapshot, false, request)
            .unwrap()
            .finish()
            .unwrap();

        assert!(stems.join("0-fm4.wav").exists());
        assert!(stems.join("1-fm4.wav").exists());
        assert!(stems.join("2-chrd.wav").exists());
    }

    #[test]
    fn expansion_voices_export_audible_independent_stems() {
        let temp =
            StagingDirectory::new(&std::env::temp_dir().join("leviathan-test-expansion")).unwrap();
        let stems = temp.path.join("stems");
        let mut snapshot = project();
        let engines = [
            MachineKind::CzPhaseDist,
            MachineKind::PolivoksSub,
            MachineKind::VastFunSynth,
            MachineKind::ElectroPerc,
            MachineKind::WestCoastLpg,
            MachineKind::OtisTranswave,
            MachineKind::FourOpFm,
            MachineKind::AcidLead,
        ];
        for (lane, engine) in engines.into_iter().enumerate() {
            snapshot.lane_patches[lane] = LanePatch::for_machine(engine);
            snapshot.patterns[0].lanes[lane][0] = NoteCell {
                active: true,
                midi: 53 + lane as u8 * 7,
                velocity: 127,
                gate_fraction: 0.95,
                ..NoteCell::default()
            };
        }
        let settings = ExportSettings {
            stems: true,
            tail_seconds: 0.01,
            ..ExportSettings::default()
        };
        ExportJob::start(
            snapshot,
            false,
            ExportRequest {
                settings,
                destination: stems.clone(),
            },
        )
        .unwrap()
        .finish()
        .unwrap();
        for (lane, engine) in engines.into_iter().enumerate() {
            let name = stem_filename(lane, &LanePatch::for_machine(engine));
            let decoded = decode_wav_bytes(&name, &fs::read(stems.join(&name)).unwrap()).unwrap();
            assert_eq!(decoded.original_frames, 1230);
            assert!(decoded.peaks.iter().any(|&peak| peak > 0.015), "{name}");
        }
    }

    #[test]
    fn droid_voices_export_named_stereo_stems_and_saved_controls_change_audio() {
        let temp = StagingDirectory::new(&std::env::temp_dir().join("leviathan-test-droid")).unwrap();
        let groups = [
            [MachineKind::DroidFoldedPhase, MachineKind::DroidFm,
                MachineKind::DroidInharmonic, MachineKind::DroidPhaseFeedback],
            [MachineKind::DroidResonator, MachineKind::DroidCoupledPhase,
                MachineKind::DroidNeural, MachineKind::DroidRecurrent],
        ];
        for (group, engines) in groups.into_iter().enumerate() {
            let stems = temp.path.join(format!("stems-{group}"));
            let mut snapshot = project();
            for lane in 0..NUM_LANES {
                let engine = engines[lane % engines.len()];
                snapshot.lane_patches[lane] = LanePatch::for_machine(engine);
                snapshot.lane_patches[lane].params[0] = if lane < 4 { 0.1 } else { 0.9 };
                snapshot.patterns[0].lanes[lane][0] = NoteCell {
                    active: true,
                    midi: 60,
                    velocity: 100,
                    gate_fraction: 0.95,
                    ..NoteCell::default()
                };
            }
            ExportJob::start(snapshot, false, ExportRequest {
                settings: ExportSettings { stems: true, tail_seconds: 0.01, ..ExportSettings::default() },
                destination: stems.clone(),
            }).unwrap().finish().unwrap();
            for (lane, engine) in engines.into_iter().enumerate() {
                let first_name = stem_filename(lane, &LanePatch::for_machine(engine));
                let other_name = stem_filename(lane + 4, &LanePatch::for_machine(engine));
                let first = decode_wav_bytes(&first_name, &fs::read(stems.join(&first_name)).unwrap()).unwrap();
                let other = decode_wav_bytes(&other_name, &fs::read(stems.join(&other_name)).unwrap()).unwrap();
                assert_eq!(first.original_frames, 1230);
                assert_eq!(other.original_frames, first.original_frames);
                // The resonator's weighted wrap impulses have a smaller
                // source peak than the continuous oscillators.
                let min_peak = if engine == MachineKind::DroidResonator { 0.001 } else { 0.015 };
                assert!(first.peaks.iter().any(|&peak| peak > min_peak), "{first_name}: {:?}", first.peaks);
                assert!(other.peaks.iter().any(|&peak| peak > min_peak), "{other_name}: {:?}", other.peaks);
                assert_ne!(first.samples, other.samples, "{engine:?} X control must affect the exported sound");
            }
        }
    }

    #[test]
    fn otis_twin_and_legacy_export_distinct_aligned_stems() {
        let temp =
            StagingDirectory::new(&std::env::temp_dir().join("leviathan-test-otis-twin")).unwrap();
        let stems = temp.path.join("stems");
        let mut snapshot = project();
        snapshot.patterns[0].lanes[5][0] = NoteCell::default();
        snapshot.lane_patches[0] = LanePatch::for_machine(MachineKind::OtisTranswave);
        snapshot.lane_patches[1] = LanePatch::for_machine(MachineKind::OtisTwin);
        snapshot.patterns[0].lanes[1][0] = snapshot.patterns[0].lanes[0][0];
        snapshot.lane_mix.channels[1] = snapshot.lane_mix.channels[0];

        let settings = ExportSettings {
            stems: true,
            tail_seconds: 0.04,
            ..ExportSettings::default()
        };
        let plan = RenderPlan::new(&snapshot, settings).unwrap();
        write_outputs(&snapshot, false, plan, &stems, &AtomicU32::new(0)).unwrap();
        let read_stem =
            |name| decode_wav_bytes(name, &fs::read(stems.join(name)).unwrap()).unwrap();
        let legacy = read_stem("0-otis.wav");
        let twin = read_stem("1-otis2.wav");
        assert_eq!(legacy.original_frames, plan.frames as usize);
        assert_eq!(twin.original_frames, plan.frames as usize);
        assert!(legacy.peaks.iter().any(|&peak| peak > 0.01));
        assert!(twin.peaks.iter().any(|&peak| peak > 0.01));
        assert_ne!(legacy.samples, twin.samples);
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn six_lane_control_demo_keeps_its_pcm_and_gets_two_neutral_lanes() {
        let fixture = crate::project::decode(include_bytes!(
            "../../../examples/control-lanes-demo.leviathan.json"
        )).unwrap();
        let channels = fixture.lane_mix.dsp_channels();
        for lane in leviathan_core::LEGACY_NUM_LANES..NUM_LANES {
            assert!(fixture.patterns.iter().all(|pattern|
                pattern.lanes[lane].iter().all(|cell| *cell == NoteCell::default())
            ));
            assert_eq!(channels[lane], leviathan_dsp::DEFAULT_LANE_CHANNELS[lane]);
            assert_eq!(fixture.lane_patches[lane], LanePatch::default());
            assert_eq!(fixture.instruments.lane_sweeps[lane], None);
        }

        let settings = ExportSettings {
            source: ExportSource::Chain,
            tail_seconds: 0.0,
            ..ExportSettings::default()
        };
        let plan = RenderPlan::new(&fixture, settings).unwrap();
        assert_eq!(plan.frames, 384_000);
        let mut wav = StereoWav::new(Vec::new(), WavEncoding::Pcm16, settings.sample_rate, plan.frames).unwrap();
        render(&fixture, false, plan, &AtomicU32::new(0), |master, _, _, _| {
            wav.write_frame(master)
        }).unwrap();
        let bytes = wav.finish().unwrap();
        let hash = wav_payload(&bytes).iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
        // FNV-1a of the 48 kHz PCM16 chain render from main at d237722.
        assert_eq!(hash, 0x86bc_91d0_eb02_eea7);
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn wave7_default_echo_and_esp_preserve_the_legacy_pcm() {
        use crate::capture::Take;
        use leviathan_core::rack_routing::LaneInput;

        let mut fixture = project();
        let mut pattern = crate::starter_pattern_bank().pop().unwrap();
        pattern.length = 16;
        pattern.swing = 0.552;
        fixture.patterns = vec![pattern];
        fixture.chain = PatternChain::default();
        fixture.master_send = 0.0;
        // Model a saved Wave 7 mix so the PCM guard covers the historical
        // strips independently of the fallback when a project omits channels.
        let legacy_mix = [
            (0.824_621_14, -0.668_698_43),
            (0.751_531_8, -0.421_323_33),
            (0.712_179_8, -0.144_335_06),
            (0.712_179_8, 0.144_335_06),
            (0.751_531_8, 0.421_323_33),
            (0.824_621_14, 0.668_698_43),
        ];
        for (channel, (level, pan)) in fixture.lane_mix.channels.iter_mut().zip(legacy_mix) {
            channel.0.level = level;
            channel.0.pan = pan;
        }
        fixture.instruments.routing.inputs[4] = LaneInput::Capture;
        fixture.instruments.take = Take::new(
            48_000,
            (0..2048)
                .map(|i| [
                    ((i * 751) % 21_817) as i16 - 10_000,
                    ((i * 491) % 18_983) as i16 - 9_000,
                ])
                .collect(),
        );
        fixture.lane_mix.channels[0].0.fx_send = 0.6;
        fixture.lane_mix.channels[4].0.fx_send = 0.5;
        fixture.bender_params.shift_norm = 0.613;

        // This golden deliberately exercises the historical FM4 implementation.
        fixture.instruments.opm.legacy_lanes = ((1u16 << NUM_LANES)-1) as u8;
        // FNV-1a of stereo PCM at 48 kHz. Dry stems retain the Wave 7
        // reference (1641232). BEND and master include the louder Space return.
        let reference = [
            ("0-kick.wav", 0xb1a9_2c2f_f309_9701),
            ("1-fm4.wav", 0xb81c_f7e0_daa9_c9ec),
            ("2-sub.wav", 0x52d2_e653_68f7_58c0),
            ("3-air.wav", 0x35ca_2c08_1a1d_bdc5),
            ("4-smpl.wav", 0xdc5c_7d59_8211_96a9),
            ("5-acid.wav", 0xeb18_d9aa_8050_1a65),
            ("bend.wav", 0x10dd_92e2_96df_0aa5),
            ("master.wav", 0x2b3f_218a_29e8_c7f9),
        ];
        let temp = StagingDirectory::new(&std::env::temp_dir().join("leviathan-wave7")).unwrap();
        let stems = temp.path.join("stems");
        let settings = ExportSettings { stems: true, ..ExportSettings::default() };
        let plan = RenderPlan::new(&fixture, settings).unwrap();
        write_outputs(&fixture, false, plan, &stems, &AtomicU32::new(0)).unwrap();
        let actual = reference.map(|(name, _)| {
            let bytes = fs::read(stems.join(name)).unwrap();
            assert_eq!(&bytes[36..40], b"data");
            assert_eq!(bytes.len() - 44, plan.frames as usize * 4);
            let hash = bytes[44..].iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, &byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            });
            (name, hash)
        });
        assert_eq!(actual, reference);
    }

    #[test]
    fn offline_export_matches_live_morph_and_timeline_performance_morph_ramp() {
        use leviathan_core::control::{ControlCell, ControlOp, ControlTarget};
        use leviathan_core::morph::MorphEntry;

        let build = |with_ramp: bool| {
            let mut p = project();
            p.patterns.truncate(1);
            p.patterns[0].length = 8;
            p.chain = PatternChain::default();
            p.instruments.performance_morph.active_a = 0;
            p.instruments.performance_morph.active_b = 1;
            p.instruments.performance_morph.live_morph = 0.0;
            p.instruments.performance_morph.snapshots[1].entries.push(MorphEntry {
                target: ControlTarget::Mixer { lane: 0, parameter: leviathan_dsp::control::MIXER_LEVEL },
                value: 0.15,
                depth: 1.0,
            });
            p.instruments.performance_morph.snapshots[1].entries.push(MorphEntry {
                target: ControlTarget::Master { parameter: leviathan_dsp::control::MASTER_DELAY_SEND },
                value: 0.85,
                depth: 1.0,
            });
            if with_ramp {
                let lane = &mut p.patterns[0].controls.lanes[0];
                lane.enabled = true;
                lane.target = ControlTarget::Performance {
                    parameter: leviathan_dsp::control::PERFORMANCE_MORPH,
                };
                lane.cells[0] = ControlCell { op: ControlOp::Set, value: 0.0, ..Default::default() };
                lane.cells[2] = ControlCell { op: ControlOp::Ramp, value: 1.0, beats: 1.0, ..Default::default() };
            }
            p
        };
        let base = build(false);
        let ramped = build(true);

        let render_samples = |project: &Project| {
            let settings = ExportSettings { tail_seconds: 0.0, ..ExportSettings::default() };
            let plan = RenderPlan::new(project, settings).unwrap();
            let mut out = Vec::with_capacity(plan.frames as usize);
            render(project, false, plan, &AtomicU32::new(0), |master, _, _, _| {
                out.push(master);
                Ok(())
            })
            .unwrap();
            out
        };

        let mut replay = build(false);
        replay.instruments.shader_bus.route.lane = Some(0);
        replay.instruments.shader_bus.mapping.morph = 100;
        replay.instruments.shader_bus.take = Some(crate::shader_bus::Take {
            target: crate::shader_bus::Target::Pattern(0), lane: 0, words: vec![255],
        });
        let mut at_b = build(false);
        at_b.instruments.performance_morph.live_morph = 1.0;
        let replayed = render_samples(&replay);
        assert_eq!(replayed, render_samples(&at_b));
        assert_ne!(replayed, render_samples(&base));
        let dry = render_samples(&base);
        let wet = render_samples(&ramped);
        assert_eq!(dry.len(), wet.len());
        let diff: f32 = dry
            .iter()
            .zip(&wet)
            .map(|(a, b)| (a[0] - b[0]).abs() + (a[1] - b[1]).abs())
            .sum();
        assert!(diff > 5.0, "expected audible morph ramp divergence in WAV export, got {diff}");
    }
}

#[cfg(test)]
pub(crate) fn gesture_test_render(project: &Project) -> Vec<[f32; 2]> {
    let plan = RenderPlan::new(project, ExportSettings {
        source: ExportSource::Chain, sample_rate: 48000, tail_seconds: 0., ..Default::default()
    }).unwrap();
    let mut samples = Vec::new();
    render(project, false, plan, &AtomicU32::new(0), |master, _, _, _| {
        samples.push(master);
        Ok(())
    }).unwrap();
    samples
}

#[cfg(all(test,target_os="linux"))]
pub(crate) fn audition_frames(song:&Project,stages:crate::plugin_ui::Stages,path:&std::path::Path){
 use std::io::Write;
 let plan=RenderPlan::new(song,ExportSettings{stems:true,loops:2,tail_seconds:0.,..Default::default()}).unwrap();
 let mut out=std::io::BufWriter::new(std::fs::File::create(path).unwrap());
 render_observed(song,false,plan,&AtomicU32::new(0),None,None,stages,|master,stems,_,_,_,_|{
    for frame in [master,stems[6],stems[5]]{for x in frame {out.write_all(&x.to_le_bytes())?;}}
    Ok(())
 }).unwrap();
}
