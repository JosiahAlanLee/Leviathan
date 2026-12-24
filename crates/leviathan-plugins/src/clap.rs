// SPDX-License-Identifier: BSD-3-Clause
//! CLAP loading, parameters and state, through `clack-host`.
use crate::stage::{ClapStage, NoteInput, Ports, BLOCK};
use crate::Info;
use clack_extensions::audio_ports::{AudioPortFlags, AudioPortInfoBuffer, PluginAudioPorts};
use clack_extensions::latency::{HostLatency, HostLatencyImpl, PluginLatency};
use clack_extensions::log::{HostLog, HostLogImpl, LogSeverity};
use clack_extensions::note_ports::{HostNotePorts, HostNotePortsImpl, NoteDialect, NoteDialects, NotePortInfoBuffer, NotePortRescanFlags, PluginNotePorts};
use clack_extensions::params::*;
use clack_extensions::render::{PluginRender, RenderMode};
use clack_extensions::state::{HostState, HostStateImpl, PluginState};
use clack_extensions::thread_check::{HostThreadCheck, HostThreadCheckImpl};
use clack_host::prelude::*;
use clack_host::utils::ClapId;
use clack_host::events::{event_types::ParamValueEvent, io::EventBuffer, Pckn};
use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::ThreadId;

#[cfg(target_os="linux")]
#[path="editor.rs"]
mod editor;
const QUEUE: usize = 1024;
const MAX_CHANNELS: u32 = 64;

/// Requests a plugin makes of the host, from any thread.
#[derive(Default)]
struct Requests {
    #[cfg(target_os="linux")]
    pump: editor::Pump,
    callback: AtomicBool,
    restart: AtomicBool,
    dirty: AtomicBool,
    rescan: AtomicBool,
}

pub(crate) struct Host;
pub(crate) struct Shared {
    requests: Arc<Requests>,
    main: ThreadId,
}
pub(crate) struct Main {
    requests: Arc<Requests>,
}

impl HostHandlers for Host {
    type Shared<'a> = Shared;
    type MainThread<'a> = Main;
    type AudioProcessor<'a> = ();
    fn declare_extensions(builder: &mut HostExtensions<Self>, _: &Shared) {
        #[cfg(target_os="linux")]
        builder.register::<clack_extensions::gui::HostGui>()
            .register::<clack_extensions::timer::HostTimer>()
            .register::<clack_extensions::posix_fd::HostPosixFd>();
        builder
            .register::<HostLog>()
            .register::<HostThreadCheck>()
            .register::<HostParams>()
            .register::<HostLatency>()
            .register::<HostNotePorts>()
            .register::<HostState>();
    }
}
impl SharedHandler<'_> for Shared {
    fn request_restart(&self) { self.requests.restart.store(true, Ordering::Release); }
    // Stages process every block, so there is nothing to wake.
    fn request_process(&self) {}
    fn request_callback(&self) { self.requests.callback.store(true, Ordering::Release); }
}
impl HostLogImpl for Shared {
    // Plugins may log from the audio thread, where printing could block.
    fn log(&self, severity: LogSeverity, message: &str) {
        if self.is_main_thread() && severity >= LogSeverity::Error {
            eprintln!("Plugin {severity}: {message}");
        }
    }
}
impl HostThreadCheckImpl for Shared {
    fn is_main_thread(&self) -> bool { std::thread::current().id() == self.main }
    fn is_audio_thread(&self) -> bool { !self.is_main_thread() }
}
// Parameter changes go through `process`, which runs continuously.
impl HostParamsImplShared for Shared { fn request_flush(&self) {} }
impl MainThreadHandler<'_> for Main {}
impl HostParamsImplMainThread for Main {
    fn rescan(&self, _: ParamRescanFlags) { self.requests.rescan.store(true, Ordering::Release); }
    fn clear(&self, _: ClapId, _: ParamClearFlags) {}
}
impl HostNotePortsImpl for Main {
    fn supported_dialects(&self) -> NoteDialects { NoteDialects::CLAP | NoteDialects::MIDI }
    fn rescan(&self, _: NotePortRescanFlags) {}
}
impl HostLatencyImpl for Main { fn changed(&self) {} }
impl HostStateImpl for Main {
    fn mark_dirty(&self) { self.requests.dirty.store(true, Ordering::Release); }
}

fn text(value: Option<&CStr>) -> String {
    value.map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
fn bytes(value: &[u8]) -> String {
    String::from_utf8_lossy(value).into_owned()
}

fn open(path: &Path) -> Result<PluginEntry, String> {
    // SAFETY: loading a plugin runs its code; there is no way to check that it
    // follows the CLAP contract. Users choose what they install.
    unsafe { PluginEntry::load(path.as_os_str()) }.map_err(|e| e.to_string())
}

/// Read a file's plugin list. Runs the plugin's code: see `scan`.
pub(crate) fn describe(path: &Path) -> Result<Vec<Info>, String> {
    let entry = open(path)?;
    let factory = entry.get_plugin_factory().ok_or("contains no plugins")?;
    Ok(factory.plugin_descriptors().filter_map(|d| {
        Some(Info {
            id: d.id()?.to_str().ok()?.to_owned(),
            name: text(d.name()),
            vendor: text(d.vendor()),
            format: crate::CLAP.into(),
            path: path.to_owned(),
            // Not every effect says so, but instruments and note tools do.
            effect: d.features().any(|f| f.to_bytes() == b"audio-effect")
                || !d.features().any(|f| matches!(f.to_bytes(), b"instrument" | b"note-effect" | b"note-detector")),
            instrument: d.features().any(|f| f.to_bytes() == b"instrument"),
        })
    }).collect())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub id: ClapId,
    pub modulatable: bool,
    pub(crate) per_voice: bool,
    pub name: String,
    /// The plugin's own grouping, such as "Filter/Envelope". May be empty.
    pub group: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub stepped: bool,
    pub read_only: bool,
}

/// A running plugin, owned by the thread that loaded it.
pub struct Plugin {
    pub(crate) updates: crate::curve_update::Writer<ClapId>,
    feedback: Option<rtrb::Consumer<(f64, u32, f64)>>,
    #[cfg(target_os="linux")] editor: bool,
    /// The window an editor was given, unless Canvas supplied the parent.
    #[cfg(target_os="linux")] window: Option<crate::window::HostWindow>,
    pub output_count: usize,
    pub(crate) takes_notes: bool,
    pub(crate) lanes: Arc<std::sync::atomic::AtomicU8>,
    retired: rtrb::Consumer<Box<ClapStage>>,
    instance: PluginInstance<Host>,
    applied: Arc<AtomicU64>,
    modulation: Arc<AtomicU64>,
    audition: Arc<AtomicU64>,
    audition_hz: Arc<std::sync::atomic::AtomicU32>,
    sent: u64,
    edits: BTreeMap<u32, (u64, f64)>,
    params: Vec<Param>,
    changes: rtrb::Producer<(ClapId, f64)>,
    requests: Arc<Requests>,
    failed: Arc<AtomicBool>,
    alive: Arc<()>,
    latency: u32,
}

impl Plugin {
    pub fn load_with_edits(path: &Path, id: &str, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32, offline: bool) -> Result<(Self, ClapStage), String> {
        Self::start(&open(path)?, id, state, edits, rate, offline)
    }

    pub(crate) fn start(entry: &PluginEntry, id: &str, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32, offline: bool) -> Result<(Self, ClapStage), String> {
        let host = HostInfo::new("Leviathan", "Leviathan", "https://github.com/JosiahAlanLee/Leviathan", env!("CARGO_PKG_VERSION"))
            .map_err(|e| e.to_string())?;
        let id = CString::new(id).map_err(|_| "the plugin ID is not valid")?;
        let requests = Arc::new(Requests::default());
        let main = std::thread::current().id();
        let mut instance = PluginInstance::<Host>::new(
            |_| Shared { requests: Arc::clone(&requests), main },
            |shared| Main { requests: Arc::clone(&shared.requests) },
            entry, &id, &host,
        ).map_err(|e| e.to_string())?;

        let mut handle = instance.plugin_handle();
        if let Some(state) = state {
            let extension = handle.get_extension::<PluginState>().ok_or("the plugin cannot load saved settings")?;
            extension.load(&mut handle, &mut &state[..]).map_err(|e| e.to_string())?;
        }
        if !edits.is_empty() {
            let ext = handle.get_extension::<PluginParams>().ok_or("cannot restore plugin parameters")?;
            let mut events = EventBuffer::with_capacity(edits.len());
            for &(raw, value) in edits {
                let id = ClapId::from_raw(raw).ok_or("invalid parameter ID")?;
                if !value.is_finite() { return Err("invalid parameter value".into()); }
                events.push(&ParamValueEvent::new(0, id, Pckn::match_all(), value));
            }
            let mut inactive = instance.inactive_plugin_handle().ok_or("plugin already active")?;
            ext.flush(&mut inactive, &InputEvents::from_buffer(&events), &mut OutputEvents::void());
        }
        let mut handle = instance.plugin_handle();
        if offline {
            if let Some(render) = handle.get_extension::<PluginRender>() {
                // A plugin that refuses still renders, just in its live mode.
                let _ = render.set(&mut handle, RenderMode::Offline);
            }
        }
        let inputs = ports(&mut handle, true)?;
        let outputs = ports(&mut handle, false)?;
        if outputs.main.is_none() {
            return Err("the plugin has no audio output".into());
        }
        let note_input = note_input(&mut handle);
        let processor = instance.activate(|_, _| (), PluginAudioConfiguration {
            sample_rate: f64::from(rate),
            min_frames_count: BLOCK as u32,
            max_frames_count: BLOCK as u32,
        }).map_err(|e| e.to_string())?;
        // Latency is only defined once the plugin is active.
        let mut handle = instance.plugin_handle();
        let latency = handle.get_extension::<PluginLatency>().map_or(0, |ext| ext.get(&mut handle));

        let (changes, receiver) = rtrb::RingBuffer::new(QUEUE);
        let failed = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(());
        let mut stage = ClapStage::new(processor.into(), inputs, outputs, receiver, Arc::clone(&failed), Arc::clone(&alive));
        let (sender, retired) = rtrb::RingBuffer::new(1);
        stage.retirement = Some(sender);
        stage.note_input = note_input;
        stage.sample_rate = rate.max(1) as f32;
        stage.latency = latency.saturating_add(BLOCK as u32);
        let (updates, rx) = crate::curve_update::pair();
        stage.updates = Some(rx);
        let mut plugin = Self {
            updates,
            feedback: None,
            #[cfg(target_os="linux")] editor:false,
            #[cfg(target_os="linux")] window:None,
            audition: stage.audition.clone(), audition_hz: stage.audition_hz.clone(),
            output_count: stage.outputs_count(),
            takes_notes: note_input != NoteInput::None, lanes: stage.lanes.clone(),
            retired, modulation: stage.modulation.clone(), applied: stage.applied.clone(),
            sent: 0, edits: BTreeMap::new(), instance, params: Vec::new(),
            changes, requests, failed, alive, latency,
        };
        for &(id, value) in edits { plugin.edits.insert(id, (0, value)); }
        plugin.read_params();
        if !offline {
            let (tx, feedback) = rtrb::RingBuffer::new(QUEUE);
            let mut per_voice: Vec<_> = plugin.params.iter().filter(|p| p.per_voice)
                .map(|p| p.id.get()).collect();
            per_voice.sort_unstable();
            stage.feedback = Some(crate::stage::Feedback { tx, beat: 0., per_voice });
            plugin.feedback = Some(feedback);
        }
        Ok((plugin, stage))
    }

    fn read_params(&mut self) {
        let mut handle = self.instance.plugin_handle();
        self.params.clear();
        let Some(ext) = handle.get_extension::<PluginParams>() else { return };
        let mut buffer = ParamInfoBuffer::new();
        for index in 0..ext.count(&mut handle) {
            let Some(info) = ext.get_info(&mut handle, index, &mut buffer) else { continue };
            if info.flags.contains(ParamInfoFlags::IS_HIDDEN) || !(info.min_value < info.max_value) {
                continue;
            }
            self.params.push(Param {
                id: info.id,
                per_voice: info.flags.intersects(ParamInfoFlags::IS_AUTOMATABLE_PER_CHANNEL
                    | ParamInfoFlags::IS_AUTOMATABLE_PER_PORT | ParamInfoFlags::IS_AUTOMATABLE_PER_KEY
                    | ParamInfoFlags::IS_AUTOMATABLE_PER_NOTE_ID),
                modulatable: info.flags.contains(ParamInfoFlags::IS_MODULATABLE)
                    && !info.flags.contains(ParamInfoFlags::IS_READONLY),
                name: bytes(info.name),
                group: bytes(info.module),
                min: info.min_value,
                max: info.max_value,
                default: info.default_value,
                stepped: info.flags.contains(ParamInfoFlags::IS_STEPPED),
                read_only: info.flags.contains(ParamInfoFlags::IS_READONLY),
            });
        }
    }

    /// Pop one global editor change (block beat, parameter ID, absolute value).
    pub fn editor_change(&mut self) -> Option<(f64, u32, f64)> {
        self.feedback.as_mut()?.pop().ok()
    }
    pub fn params(&self) -> &[Param] { &self.params }

    /// Temporary modulation (zero Hz holds the offset, otherwise sine) on a running instance. None restores the patch route.
    pub fn audition(&self, target: Option<(u32, f32, f32)>) -> bool {
        let route = target.and_then(|(id, depth, hz)| {
            let p = self.params.iter().find(|p| p.id.get() == id && p.modulatable)?;
            let span = (p.max - p.min) as f32 * depth.clamp(-1., 1.);
            if !span.is_finite() || !hz.is_finite() { return None; }
            self.audition_hz.store((if hz == 0. { 0. } else { hz.clamp(0.05, 12.) }).to_bits(), Ordering::Relaxed);
            Some((u64::from(id) << 32) | u64::from(span.to_bits()))
        });
        self.audition.store(route.unwrap_or(u64::MAX), Ordering::Release);
        target.is_none() || route.is_some()
    }

    /// The plugin's current value. A change takes a block or so to show here.
    pub fn value(&mut self, index: usize) -> Option<f64> {
        let id = self.params.get(index)?.id;
        let mut handle = self.instance.plugin_handle();
        handle.get_extension::<PluginParams>()?.get_value(&mut handle, id)
    }

    /// A value as the plugin words it, such as "-6.0 dB".
    pub fn value_text(&mut self, index: usize, value: f64) -> Option<String> {
        let id = self.params.get(index)?.id;
        let mut handle = self.instance.plugin_handle();
        let mut buffer = [0_u8; 128];
        let ext = handle.get_extension::<PluginParams>()?;
        ext.value_to_text(&mut handle, id, value, &mut buffer).ok().map(|text| bytes(text))
    }

    /// One atomic publication keeps the stable CLAP id and signed depth together.
    /// A full-scale (10 V) input adds depth times the native parameter range.
    pub fn modulate(&self, target: Option<(u32, f32)>) -> bool {
        let route = target.and_then(|(id, depth)| {
            let param = self.params.iter().find(|p| p.id.get() == id && p.modulatable)?;
            let span = (param.max - param.min) as f32 * depth.clamp(-1., 1.);
            span.is_finite().then_some((u64::from(id) << 32) | u64::from(span.to_bits()))
        });
        self.modulation.store(route.unwrap_or(u64::MAX), Ordering::Release);
        target.is_none() || route.is_some()
    }

    /// Queue a change for the audio thread. False if the queue is full.
    pub fn set(&mut self, index: usize, value: f64) -> bool {
        let Some(param) = self.params.get(index) else { return false };
        if !value.is_finite() || param.read_only { return false; }
        let value = value.clamp(param.min, param.max);
        if self.changes.push((param.id, value)).is_err() { return false; }
        self.sent += 1;
        self.edits.insert(param.id.get(), (self.sent, value));
        true
    }

    /// Sample the acknowledgement BEFORE reading state. If a block completes
    /// during save, replaying the same absolute value on load is harmless.
    pub fn snapshot(&mut self) -> Result<(Option<Vec<u8>>, Vec<(u32, f64)>), String> {
        let applied = self.applied.load(Ordering::Acquire);
        let state = self.save()?;
        if state.is_some() {
            self.edits.retain(|_, (seq, _)| *seq > applied);
        }
        Ok((state, self.edits.iter().map(|(&id, &(_, value))| (id, value)).collect()))
    }

    /// Drain on the owner thread only, after the audio sender is gone.
    pub fn collect_retired(&mut self) -> bool {
        if !self.retired.is_abandoned() { return false; }
        drop(self.retired.pop());
        !self.stage_alive()
    }

    /// The plugin's settings in its own private format, or `None` if it has none.
    pub(crate) fn save(&mut self) -> Result<Option<Vec<u8>>, String> {
        let mut handle = self.instance.plugin_handle();
        let Some(ext) = handle.get_extension::<PluginState>() else { return Ok(None) };
        let mut state = Vec::new();
        ext.save(&mut handle, &mut state).map_err(|e| e.to_string())?;
        Ok(Some(state))
    }

    /// Give the plugin its main-thread time. Call about once per UI frame.
    /// Returns true if its settings changed on their own.
    pub fn idle(&mut self) -> bool {
        #[cfg(target_os="linux")] if self.editor {self.pump(); self.follow_window();}
        if self.requests.callback.swap(false, Ordering::AcqRel) {
            self.instance.call_on_main_thread_callback();
        }
        if self.requests.rescan.swap(false, Ordering::AcqRel) {
            self.read_params();
        }
        self.requests.dirty.swap(false, Ordering::AcqRel)
    }

    /// The plugin asked to be reloaded, usually because its delay changed.
    pub fn wants_restart(&self) -> bool { self.requests.restart.load(Ordering::Acquire) }
    /// The plugin reported an error while processing and is now silent.
    pub fn failed(&self) -> bool { self.failed.load(Ordering::Relaxed) }
    /// Total delay through the plugin in frames, including this host's block.
    pub fn latency(&self) -> u32 { self.latency.saturating_add(BLOCK as u32) }
    /// Whether the audio half still exists. Keep the plugin until it does not:
    /// dropped the other way round, the plugin is never closed.
    pub fn stage_alive(&self) -> bool { Arc::strong_count(&self.alive) > 1 }
}

/// Notes go to the plugin's first note port.
fn note_input(handle: &mut PluginMainThreadHandle) -> NoteInput {
    let Some(ext) = handle.get_extension::<PluginNotePorts>() else { return NoteInput::None };
    if ext.count(handle, true) == 0 { return NoteInput::None; }
    let mut buffer = NotePortInfoBuffer::new();
    let dialects = ext.get(handle, 0, true, &mut buffer).map_or(NoteDialects::empty(), |info| info.supported_dialects);
    // Native notes carry an identity, so two lanes can share a key.
    if dialects.supports(NoteDialect::Clap) {
        NoteInput::Clap
    } else if dialects.intersects(NoteDialects::MIDI | NoteDialects::MIDI_MPE) {
        NoteInput::Midi
    } else {
        NoteInput::None
    }
}

fn ports(handle: &mut PluginMainThreadHandle, input: bool) -> Result<Ports, String> {
    let Some(ext) = handle.get_extension::<PluginAudioPorts>() else { return Ok(Ports::new(&[], None)) };
    let mut channels = Vec::new();
    let mut main = None;
    let mut buffer = AudioPortInfoBuffer::new();
    for index in 0..ext.count(handle, input) {
        let info = ext.get(handle, index, input, &mut buffer).ok_or("the plugin did not describe its audio ports")?;
        if info.channel_count > MAX_CHANNELS {
            return Err(format!("the plugin wants {} channels on one port", info.channel_count));
        }
        if info.flags.contains(AudioPortFlags::IS_MAIN) && main.is_none() {
            main = Some(channels.len());
        }
        channels.push(info.channel_count as usize);
    }
    // Some plugins forget to mark a main port. The first one is the convention.
    let main = main.or((!channels.is_empty()).then_some(0)).filter(|&i| channels[i] > 0);
    Ok(Ports::new(&channels, main))
}
