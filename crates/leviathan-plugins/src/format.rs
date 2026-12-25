// SPDX-License-Identifier: BSD-3-Clause
//! Format-neutral ownership and audio-stage dispatch.
use crate::clap;
use crate::loading::Load;
use crate::stage::ClapStage;
use crate::vst3;
use crate::{format_for_path, Param, Transport, Voice, CLAP, VST3};
#[cfg(target_os = "macos")]
use crate::{au, loading::Loading, AU};
use std::sync::atomic::Ordering;
use clack_host::utils::ClapId;
use std::path::Path;

pub struct Plugin(PluginInner);
enum PluginInner {
    Clap(clap::Plugin),
    Vst3(vst3::Plugin),
    #[cfg(target_os = "macos")]
    Au(au::Plugin),
}

pub struct Stage(StageInner);
enum StageInner {
    Clap(ClapStage),
    Vst3(vst3::Stage),
    #[cfg(target_os = "macos")]
    Au(au::Stage),
}

/// The same call on whichever format is inside.
macro_rules! each {
    ($inner:ident, $value:expr, $it:ident => $call:expr) => {
        match $value {
            $inner::Clap($it) => $call,
            $inner::Vst3($it) => $call,
            #[cfg(target_os = "macos")]
            $inner::Au($it) => $call,
        }
    };
}

impl Plugin {
    pub(crate) fn from_clap(plugin: clap::Plugin) -> Self { Self(PluginInner::Clap(plugin)) }

    pub fn format(&self) -> &'static str {
        match &self.0 {
            PluginInner::Clap(_) => CLAP,
            PluginInner::Vst3(_) => VST3,
            #[cfg(target_os = "macos")]
            PluginInner::Au(_) => AU,
        }
    }

    /// Load a plugin from its bundle. The owner thread retains all COM and
    /// format-specific teardown; the returned stage borrows the audio half.
    pub fn load(path: &Path, id: &str, state: Option<&[u8]>, rate: u32, offline: bool) -> Result<(Self, Stage), String> {
        Self::load_with_edits(path, id, state, &[], rate, offline)
    }

    /// Waits for a plugin that takes its time; see [`Plugin::start`].
    pub fn load_with_edits(path: &Path, id: &str, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32, offline: bool) -> Result<(Self, Stage), String> {
        match Self::start(path, id, state, edits, rate, offline)? {
            Load::Ready(plugin, stage) => Ok((plugin, stage)),
            Load::Later(loading) => loading.wait(),
        }
    }

    /// Load a plugin without waiting for one that the system creates in its own
    /// time. Only Audio Units do that; the rest are ready on return.
    pub fn start(path: &Path, id: &str, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32, offline: bool) -> Result<Load, String> {
        let (plugin, stage) = match format_for_path(path) {
            Some(CLAP) => {
                let (plugin, stage) = clap::Plugin::load_with_edits(path, id, state, edits, rate, offline)?;
                (Self::from_clap(plugin), Stage(StageInner::Clap(stage)))
            }
            Some(VST3) => {
                let (plugin, stage) = vst3::Plugin::load(path, id, state, edits, rate, offline)?;
                (Self(PluginInner::Vst3(plugin)), Stage(StageInner::Vst3(stage)))
            }
            #[cfg(target_os = "macos")]
            Some(AU) if au::loads_later(id) => return Self::start_later(id, state, edits, rate, offline).map(Load::Later),
            #[cfg(target_os = "macos")]
            Some(AU) => Self::from_au(au::Plugin::load(id, state, edits, rate, offline)?),
            _ => return Err("unsupported plugin file extension".into()),
        };
        Ok(Load::Ready(plugin, stage))
    }

    #[cfg(target_os = "macos")]
    fn from_au((plugin, stage): (au::Plugin, au::Stage)) -> (Self, Stage) {
        (Self(PluginInner::Au(plugin)), Stage(StageInner::Au(stage)))
    }

    #[cfg(target_os = "macos")]
    fn start_later(id: &str, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32, offline: bool) -> Result<Loading, String> {
        let mut poll = au::Plugin::load_later(id, state, edits, rate, offline)?;
        Ok(Loading::new(move || Some(poll()?.map(Self::from_au))))
    }

    /// Load any Audio Unit the way some insist on, so tests can use Apple's.
    #[cfg(all(target_os = "macos", feature = "test-plugin"))]
    pub fn start_audio_unit_later(id: &str, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32) -> Result<Loading, String> {
        Self::start_later(id, state, edits, rate, false)
    }

    pub fn editor_change(&mut self) -> Option<(f64, u32, f64)> {
        each!(PluginInner, &mut self.0, p => p.editor_change())
    }
    pub fn params(&self) -> &[Param] {
        each!(PluginInner, &self.0, p => p.params())
    }
    pub fn audition(&self, target: Option<(u32, f32, f32)>) -> bool {
        each!(PluginInner, &self.0, p => p.audition(target))
    }
    pub fn value(&mut self, index: usize) -> Option<f64> {
        each!(PluginInner, &mut self.0, p => p.value(index))
    }
    pub fn value_text(&mut self, index: usize, value: f64) -> Option<String> {
        each!(PluginInner, &mut self.0, p => p.value_text(index, value))
    }
    pub fn modulate(&self, target: Option<(u32, f32)>) -> bool {
        each!(PluginInner, &self.0, p => p.modulate(target))
    }
    pub fn set(&mut self, index: usize, value: f64) -> bool {
        each!(PluginInner, &mut self.0, p => p.set(index, value))
    }
    pub fn snapshot(&mut self) -> Result<(Option<Vec<u8>>, Vec<(u32, f64)>), String> {
        each!(PluginInner, &mut self.0, p => p.snapshot())
    }
    #[cfg(test)]
    pub(crate) fn save(&mut self) -> Result<Option<Vec<u8>>, String> {
        each!(PluginInner, &mut self.0, p => p.save())
    }
    pub fn collect_retired(&mut self) -> bool {
        each!(PluginInner, &mut self.0, p => p.collect_retired())
    }
    /// Refresh a validated project take without reopening the editor.
    pub fn replace_curves(&mut self, curves: &std::collections::BTreeMap<u32, Vec<(f64, f64)>>) -> Result<(), String> {
        if curves.len() > crate::stage::MAX_CHANGES { return Err("Too many curves".into()); }
        let mut bank = Vec::with_capacity(curves.len());
        for (&id, points) in curves {
            let p = self.params().iter().find(|p| p.id.get() == id && !p.read_only)
                .ok_or("Missing automation target")?;
            if points.is_empty() || points.windows(2).any(|w| w[0].0 >= w[1].0)
                || points.iter().any(|&(b,v)| !b.is_finite() || b < 0. || !v.is_finite()) {
                return Err("Invalid automation point".into());
            }
            bank.push((p.id, points.iter().map(|&(b,v)| (b,v.clamp(p.min,p.max))).collect(), None));
        }
        match &mut self.0 {
            PluginInner::Clap(p) => p.updates.submit(bank),
            PluginInner::Vst3(p) => p.updates.submit(bank.into_iter().map(|(id,v,i)| (id.get(),v,i)).collect()),
            #[cfg(target_os = "macos")]
            PluginInner::Au(p) => p.updates.submit(bank.into_iter().map(|(id,v,i)| (id.get(),v,i)).collect()),
        }
        Ok(())
    }
    pub fn idle(&mut self) -> bool {
        each!(PluginInner, &mut self.0, p => p.updates.poll());
        each!(PluginInner, &mut self.0, p => p.idle())
    }
    pub fn wants_restart(&self) -> bool {
        each!(PluginInner, &self.0, p => p.wants_restart())
    }
    pub fn failed(&self) -> bool {
        each!(PluginInner, &self.0, p => p.failed())
    }
    pub fn latency(&self) -> u32 {
        each!(PluginInner, &self.0, p => p.latency())
    }
    pub fn stage_alive(&self) -> bool {
        each!(PluginInner, &self.0, p => p.stage_alive())
    }
    pub fn output_count(&self) -> usize {
        if let PluginInner::Clap(p) = &self.0 { p.output_count } else { 1 }
    }

    /// Whether the plugin listens to notes. Some effects do too.
    pub fn takes_notes(&self) -> bool {
        each!(PluginInner, &self.0, p => p.takes_notes)
    }
    /// Choose the tracker lanes that play it, one bit each. Takes effect at once.
    pub fn set_lanes(&self, lanes: u8) {
        each!(PluginInner, &self.0, p => p.lanes.store(lanes, Ordering::Relaxed))
    }

    /// Whether to offer the plugin's own window. Opening it can still fail.
    pub fn has_editor(&mut self) -> bool {
        each!(PluginInner, &mut self.0, p => p.has_editor())
    }

    /// Open the plugin's own window, from the interface thread. `idle` runs it and notices when the user
    /// closes it; call that often while `editor_open`.
    pub fn open_editor(&mut self, title: &str) -> Result<(), String> {
        each!(PluginInner, &mut self.0, p => p.open_editor(title))
    }
    pub fn editor_open(&self) -> bool {
        each!(PluginInner, &self.0, p => p.editor_open())
    }
    pub fn close_editor(&mut self) {
        each!(PluginInner, &mut self.0, p => p.close_editor())
    }

    #[cfg(target_os = "linux")]
    pub fn attach_editor(&mut self, parent: u64, stage: &mut Stage) -> Result<(u32, u32), String> {
        match (&mut self.0, &mut stage.0) {
            (PluginInner::Clap(plugin), StageInner::Clap(stage)) => plugin.attach_editor(parent, stage),
            (PluginInner::Vst3(_), StageInner::Vst3(_)) => Err("VST3 native editors are not implemented yet".into()),
            _ => Err("plugin format and audio stage do not match".into()),
        }
    }
}

impl Stage {
    #[cfg(feature = "test-plugin")]
    pub(crate) fn from_clap(stage: ClapStage) -> Self { Self(StageInner::Clap(stage)) }

    pub fn output(&self) -> [f32; 2] {
        each!(StageInner, &self.0, s => s.output())
    }
    pub fn push(&mut self, input: [f32; 2], transport: Transport) {
        self.push_with_cv(input, transport, 0.0);
    }
    pub fn push_with_cv(&mut self, input: [f32; 2], transport: Transport, volts: f32) {
        each!(StageInner, &mut self.0, s => s.push_with_cv(input, transport, volts))
    }
    /// The lanes chosen with [`Plugin::set_lanes`], or none if it ignores notes.
    pub fn lanes(&self) -> u8 {
        if !self.takes_notes() { return 0; }
        each!(StageInner, &self.0, s => s.lanes.load(Ordering::Relaxed))
    }
    pub fn takes_notes(&self) -> bool {
        match &self.0 {
            StageInner::Clap(s) => s.note_input != crate::stage::NoteInput::None,
            StageInner::Vst3(s) => s.takes_notes(),
            #[cfg(target_os = "macos")]
            StageInner::Au(s) => s.takes_notes(),
        }
    }
    /// Report a voice (see [`crate::VOICES`]) for the frame about to be pushed.
    /// Do it every frame: notes start and stop as its gate and pitch change.
    pub fn play(&mut self, index: usize, voice: Voice) {
        each!(StageInner, &mut self.0, s => s.play(index, voice))
    }
    pub fn set_motion(&mut self, points: Vec<(f64, Option<(u32, f32, f32)>)>) -> Result<(), String> {
        match &mut self.0 {
            StageInner::Clap(s) => { s.set_motion(points); Ok(()) }
            StageInner::Vst3(s) => s.set_motion(points),
            #[cfg(target_os = "macos")]
            StageInner::Au(s) => s.set_motion(points),
        }
    }
    pub fn add_curve(&mut self, id: ClapId, points: Vec<(f64, f64)>) -> Result<(), String> {
        match &mut self.0 {
            StageInner::Clap(s) => { s.add_curve(id, points); Ok(()) }
            StageInner::Vst3(s) => s.add_curve(id, points),
            #[cfg(target_os = "macos")]
            StageInner::Au(s) => s.add_curve(id, points),
        }
    }
    pub fn failed(&self) -> bool {
        each!(StageInner, &self.0, s => s.failed())
    }
    pub fn select_output(&mut self, port: usize) -> bool {
        if let StageInner::Clap(s) = &mut self.0 { s.select_output(port) } else { port == 0 }
    }
    pub fn latency(&self) -> u32 {
        each!(StageInner, &self.0, s => s.latency())
    }
    pub fn reset(&mut self) {
        each!(StageInner, &mut self.0, s => s.reset())
    }
    pub fn retire(self: Box<Self>) {
        each!(StageInner, self.0, stage => Box::new(stage).retire())
    }
    pub fn stop(&mut self) {
        each!(StageInner, &mut self.0, s => s.stop())
    }
}
