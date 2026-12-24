// SPDX-License-Identifier: BSD-3-Clause
//! Format-neutral ownership and audio-stage dispatch.
use crate::clap;
use crate::stage::ClapStage;
use crate::vst3;
use crate::{format_for_path, Param, Transport, Voice, CLAP, VST3};
use std::sync::atomic::Ordering;
use clack_host::utils::ClapId;
use std::path::Path;

pub struct Plugin(PluginInner);
enum PluginInner {
    Clap(clap::Plugin),
    Vst3(vst3::Plugin),
}

pub struct Stage(StageInner);
enum StageInner {
    Clap(ClapStage),
    Vst3(vst3::Stage),
}

impl Plugin {
    pub(crate) fn from_clap(plugin: clap::Plugin) -> Self { Self(PluginInner::Clap(plugin)) }

    pub fn format(&self) -> &'static str {
        match &self.0 { PluginInner::Clap(_) => CLAP, PluginInner::Vst3(_) => VST3 }
    }

    /// Load a plugin from its bundle. The owner thread retains all COM and
    /// format-specific teardown; the returned stage borrows the audio half.
    pub fn load(path: &Path, id: &str, state: Option<&[u8]>, rate: u32, offline: bool) -> Result<(Self, Stage), String> {
        Self::load_with_edits(path, id, state, &[], rate, offline)
    }

    pub fn load_with_edits(path: &Path, id: &str, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32, offline: bool) -> Result<(Self, Stage), String> {
        match format_for_path(path) {
            Some(CLAP) => {
                let (plugin, stage) = clap::Plugin::load_with_edits(path, id, state, edits, rate, offline)?;
                Ok((Self::from_clap(plugin), Stage(StageInner::Clap(stage))))
            }
            Some(VST3) => {
                let (plugin, stage) = vst3::Plugin::load(path, id, state, edits, rate, offline)?;
                Ok((Self(PluginInner::Vst3(plugin)), Stage(StageInner::Vst3(stage))))
            }
            _ => Err("unsupported plugin file extension".into()),
        }
    }

    pub fn editor_change(&mut self) -> Option<(f64, u32, f64)> {
        match &mut self.0 { PluginInner::Clap(p) => p.editor_change(), PluginInner::Vst3(p) => p.feedback.pop().ok() }
    }
    pub fn params(&self) -> &[Param] {
        match &self.0 { PluginInner::Clap(p) => p.params(), PluginInner::Vst3(p) => p.params() }
    }
    pub fn audition(&self, target: Option<(u32, f32, f32)>) -> bool {
        match &self.0 { PluginInner::Clap(p) => p.audition(target), PluginInner::Vst3(p) => p.audition(target) }
    }
    pub fn value(&mut self, index: usize) -> Option<f64> {
        match &mut self.0 { PluginInner::Clap(p) => p.value(index), PluginInner::Vst3(p) => p.value(index) }
    }
    pub fn value_text(&mut self, index: usize, value: f64) -> Option<String> {
        match &mut self.0 { PluginInner::Clap(p) => p.value_text(index, value), PluginInner::Vst3(p) => p.value_text(index, value) }
    }
    pub fn modulate(&self, target: Option<(u32, f32)>) -> bool {
        match &self.0 { PluginInner::Clap(p) => p.modulate(target), PluginInner::Vst3(p) => p.modulate(target) }
    }
    pub fn set(&mut self, index: usize, value: f64) -> bool {
        match &mut self.0 { PluginInner::Clap(p) => p.set(index, value), PluginInner::Vst3(p) => p.set(index, value) }
    }
    pub fn snapshot(&mut self) -> Result<(Option<Vec<u8>>, Vec<(u32, f64)>), String> {
        match &mut self.0 { PluginInner::Clap(p) => p.snapshot(), PluginInner::Vst3(p) => p.snapshot() }
    }
    #[cfg(test)]
    pub(crate) fn save(&mut self) -> Result<Option<Vec<u8>>, String> {
        match &mut self.0 { PluginInner::Clap(p) => p.save(), PluginInner::Vst3(p) => p.save() }
    }
    pub fn collect_retired(&mut self) -> bool {
        match &mut self.0 { PluginInner::Clap(p) => p.collect_retired(), PluginInner::Vst3(p) => p.collect_retired() }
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
        }
        Ok(())
    }
    pub fn idle(&mut self) -> bool {
        match &mut self.0 {
            PluginInner::Clap(p) => p.updates.poll(),
            PluginInner::Vst3(p) => p.updates.poll(),
        }
        match &mut self.0 { PluginInner::Clap(p) => p.idle(), PluginInner::Vst3(p) => p.idle() }
    }
    pub fn wants_restart(&self) -> bool {
        match &self.0 { PluginInner::Clap(p) => p.wants_restart(), PluginInner::Vst3(p) => p.wants_restart() }
    }
    pub fn failed(&self) -> bool {
        match &self.0 { PluginInner::Clap(p) => p.failed(), PluginInner::Vst3(p) => p.failed() }
    }
    pub fn latency(&self) -> u32 {
        match &self.0 { PluginInner::Clap(p) => p.latency(), PluginInner::Vst3(p) => p.latency() }
    }
    pub fn stage_alive(&self) -> bool {
        match &self.0 { PluginInner::Clap(p) => p.stage_alive(), PluginInner::Vst3(p) => p.stage_alive() }
    }
    pub fn output_count(&self) -> usize {
        match &self.0 { PluginInner::Clap(p) => p.output_count, PluginInner::Vst3(_) => 1 }
    }

    /// Whether the plugin listens to notes. Some effects do too.
    pub fn takes_notes(&self) -> bool {
        match &self.0 { PluginInner::Clap(p) => p.takes_notes, PluginInner::Vst3(p) => p.takes_notes }
    }
    /// Choose the tracker lanes that play it, one bit each. Takes effect at once.
    pub fn set_lanes(&self, lanes: u8) {
        match &self.0 { PluginInner::Clap(p) => &p.lanes, PluginInner::Vst3(p) => &p.lanes }
            .store(lanes, Ordering::Relaxed);
    }

    /// Whether to offer the plugin's own window. Opening it can still fail.
    pub fn has_editor(&mut self) -> bool {
        match &mut self.0 {
            #[cfg(target_os = "linux")]
            PluginInner::Clap(p) => p.has_editor(),
            #[cfg(not(target_os = "linux"))]
            PluginInner::Clap(_) => false,
            PluginInner::Vst3(p) => p.has_editor(),
        }
    }

    /// Open the plugin's own window. `idle` runs it and notices when the user
    /// closes it; call that often while `editor_open`.
    #[cfg(target_os = "linux")]
    pub fn open_editor(&mut self, title: &str) -> Result<(), String> {
        match &mut self.0 { PluginInner::Clap(p) => p.open_editor(title), PluginInner::Vst3(p) => p.open_editor(title) }
    }
    #[cfg(target_os = "linux")]
    pub fn editor_open(&self) -> bool {
        match &self.0 { PluginInner::Clap(p) => p.editor_open(), PluginInner::Vst3(p) => p.editor_open() }
    }
    #[cfg(target_os = "linux")]
    pub fn close_editor(&mut self) {
        match &mut self.0 { PluginInner::Clap(p) => p.close_editor(), PluginInner::Vst3(p) => p.close_editor() }
    }
    #[cfg(not(target_os = "linux"))]
    pub fn open_editor(&mut self, _title: &str) -> Result<(), String> { Err("plugin windows only open on Linux so far".into()) }
    #[cfg(not(target_os = "linux"))]
    pub fn editor_open(&self) -> bool { false }
    #[cfg(not(target_os = "linux"))]
    pub fn close_editor(&mut self) {}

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
        match &self.0 { StageInner::Clap(s) => s.output(), StageInner::Vst3(s) => s.output() }
    }
    pub fn push(&mut self, input: [f32; 2], transport: Transport) {
        self.push_with_cv(input, transport, 0.0);
    }
    pub fn push_with_cv(&mut self, input: [f32; 2], transport: Transport, volts: f32) {
        match &mut self.0 {
            StageInner::Clap(s) => s.push_with_cv(input, transport, volts),
            StageInner::Vst3(s) => s.push_with_cv(input, transport, volts),
        }
    }
    /// The lanes chosen with [`Plugin::set_lanes`], or none if it ignores notes.
    pub fn lanes(&self) -> u8 {
        if !self.takes_notes() { return 0; }
        match &self.0 { StageInner::Clap(s) => &s.lanes, StageInner::Vst3(s) => &s.lanes }.load(Ordering::Relaxed)
    }
    pub fn takes_notes(&self) -> bool {
        match &self.0 {
            StageInner::Clap(s) => s.note_input != crate::stage::NoteInput::None,
            StageInner::Vst3(s) => s.takes_notes(),
        }
    }
    /// Report a voice (see [`crate::VOICES`]) for the frame about to be pushed.
    /// Do it every frame: notes start and stop as its gate and pitch change.
    pub fn play(&mut self, index: usize, voice: Voice) {
        match &mut self.0 { StageInner::Clap(s) => s.play(index, voice), StageInner::Vst3(s) => s.play(index, voice) }
    }
    pub fn set_motion(&mut self, points: Vec<(f64, Option<(u32, f32, f32)>)>) -> Result<(), String> {
        match &mut self.0 {
            StageInner::Clap(s) => { s.set_motion(points); Ok(()) }
            StageInner::Vst3(s) => s.set_motion(points),
        }
    }
    pub fn add_curve(&mut self, id: ClapId, points: Vec<(f64, f64)>) -> Result<(), String> {
        match &mut self.0 {
            StageInner::Clap(s) => { s.add_curve(id, points); Ok(()) }
            StageInner::Vst3(s) => s.add_curve(id, points),
        }
    }
    pub fn failed(&self) -> bool {
        match &self.0 { StageInner::Clap(s) => s.failed(), StageInner::Vst3(s) => s.failed() }
    }
    pub fn select_output(&mut self, port: usize) -> bool {
        match &mut self.0 { StageInner::Clap(s) => s.select_output(port), StageInner::Vst3(_) => port == 0 }
    }
    pub fn latency(&self) -> u32 {
        match &self.0 { StageInner::Clap(s) => s.latency(), StageInner::Vst3(s) => s.latency() }
    }
    pub fn reset(&mut self) {
        match &mut self.0 { StageInner::Clap(s) => s.reset(), StageInner::Vst3(s) => s.reset() }
    }
    pub fn retire(self: Box<Self>) {
        match self.0 {
            StageInner::Clap(stage) => Box::new(stage).retire(),
            StageInner::Vst3(stage) => Box::new(stage).retire(),
        }
    }
    pub fn stop(&mut self) {
        match &mut self.0 { StageInner::Clap(s) => s.stop(), StageInner::Vst3(s) => s.stop() }
    }
}
