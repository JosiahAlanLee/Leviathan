// SPDX-License-Identifier: BSD-3-Clause
//! Host-owned patch runtime storage. Construct only during setup, never on the audio callback.
use leviathan_core::{CvFrame, NUM_LANES};
use leviathan_dsp::patchbay::{
    PatchGraph, PatchHost, PatchState, PatchTelemetry, PreVoiceOverrides, RuntimeError,
    MAX_DELAY_SLOTS, MAX_PICKUP_SLOTS, MAX_SEANCE_SLOTS,
};
use leviathan_dsp::patch_delay::delay_capacity;
use leviathan_dsp::pickup_loop_capacity;
use leviathan_dsp::sampler::{ExtendedMemory, SampleBank};
use leviathan_dsp::seance::SeanceRow;
use leviathan_dsp::patchbay::MAX_PLUGIN_SLOTS;
use leviathan_plugins::{Stage, Transport};
use std::cell::RefCell;

struct Storage {
    state: Box<PatchState>,
    rows: Box<[SeanceRow]>,
    loop_storage: Box<[[f32; 2]]>,
    delay_storage: Box<[[f32; 2]]>,
}
#[derive(Default)]
struct Plugins {
    stages: [Option<(u16, Box<Stage>)>; MAX_PLUGIN_SLOTS],
    returns: Option<rtrb::Producer<Box<Stage>>>,
}
impl Plugins {
    /// Closing a plugin frees memory, so the audio thread hands it back instead.
    fn retire(&mut self, mut stage: Box<Stage>) {
        stage.stop();
        let refused = match &mut self.returns {
            Some(returns) => returns.push(stage).err().map(|rtrb::PushError::Full(stage)| stage),
            None => Some(stage),
        };
        // With nowhere to send it, leaking beats freeing it here.
        std::mem::forget(refused);
    }
}
pub(crate) struct PatchHostBox {
    plugins: RefCell<Plugins>,
    storage: RefCell<Storage>,
    cable_key: std::cell::Cell<u64>,
}
impl PatchHostBox {
    pub(crate) fn new(rate: f32) -> Self {
        let state = crate::init_box(|slot| PatchState::init(slot, rate));
        let mut rows = Box::<[SeanceRow]>::new_uninit_slice(MAX_SEANCE_SLOTS * 2);
        for row in &mut rows {
            SeanceRow::init(row);
        }
        // SAFETY: every row in the allocation was initialized.
        let rows = unsafe { rows.assume_init() };
        let loop_storage = vec![[0.0; 2]; MAX_PICKUP_SLOTS * pickup_loop_capacity(rate)]
            .into_boxed_slice();
        let delay_storage = vec![[0.0; 2]; MAX_DELAY_SLOTS * delay_capacity(rate)].into_boxed_slice();
        Self {
            plugins: Default::default(),
            cable_key: Default::default(),
            storage: RefCell::new(Storage { state, rows, loop_storage, delay_storage }),
        }
    }
    pub(crate) fn set_graph(&self, graph: &PatchGraph) -> Result<(), RuntimeError> {
        let mut storage = self.storage.borrow_mut();
        let Storage {
            state,
            rows,
            loop_storage,
            ..
        } = &mut *storage;
        match state.set_graph(*graph, rows) {
            Ok(()) => {
                self.cable_key.set(crate::cable_monitor::key(graph));
                state.clear_pending_loops(loop_storage);
                Ok(())
            }
            Err(e) => {
                // Do not leave a previous song's graph running after a failed load.
                // Preserve the UI draft, but explicitly disarm runtime and report.
                let mut disabled = PatchGraph::default();
                disabled.enabled = false;
                let _ = state.set_graph(disabled, rows);
                state.clear_pending_loops(loop_storage);
                self.cable_key.set(0);
                state.telemetry.runtime_error = Some(e);
                Err(e)
            }
        }
    }
    pub(crate) fn set_plugin_return(&self, producer: rtrb::Producer<Box<Stage>>) {
        self.plugins.borrow_mut().returns = Some(producer);
    }
    pub(crate) fn install_plugin(&self, node: u16, stage: Box<Stage>) {
        self.remove_plugin(node);
        let mut plugins = self.plugins.borrow_mut();
        match plugins.stages.iter_mut().find(|slot| slot.is_none()) {
            Some(slot) => *slot = Some((node, stage)),
            None => plugins.retire(stage),
        }
    }
    pub(crate) fn remove_plugin(&self, node: u16) {
        self.retire_plugins(|id| id == node);
    }
    pub(crate) fn remove_all_plugins(&self) {
        self.retire_plugins(|_| true);
    }
    fn retire_plugins(&self, matches: impl Fn(u16) -> bool) {
        let mut plugins = self.plugins.borrow_mut();
        for i in 0..MAX_PLUGIN_SLOTS {
            if plugins.stages[i].as_ref().is_some_and(|(id, _)| matches(*id)) {
                if let Some((_, stage)) = plugins.stages[i].take() {
                    plugins.retire(stage);
                }
            }
        }
    }
    pub(crate) fn reset_transport(&self) {
        let mut storage = self.storage.borrow_mut();
        let Storage {
            state,
            rows,
            loop_storage,
            ..
        } = &mut *storage;
        let error = state.telemetry.runtime_error;
        state.reset_transport(rows);
        state.clear_pending_loops(loop_storage);
        // A transport reset does not make a rejected installation runnable.
        // Keep its diagnostic until a valid graph is explicitly installed.
        state.telemetry.runtime_error = error;
    }
    /// Sample both instruments only when a visual or telemetry frame is due.
    pub(crate) fn visual_scope(host: Option<&Self>, mut scope: leviathan_gpu::AudioScopeSnapshot)
        -> leviathan_gpu::AudioScopeSnapshot
    {
        if let Some(host) = host {
            let storage = host.storage.borrow();
            scope.helix = storage.state.helix_frame();
            scope.kinetic = storage.state.kinetic_frame();
        }
        scope
    }
    pub(crate) fn cable_report(&self) -> crate::cable_monitor::Report {
        crate::cable_monitor::Report {
            key: self.cable_key.get(),
            bits: self.storage.borrow().state.take_cable_activity(),
        }
    }
    pub(crate) fn telemetry(&self) -> PatchTelemetry {
        self.storage.borrow().state.telemetry_snapshot()
    }
    pub(crate) fn probe_frames(&self, frames: &mut [(u16, [f32; 2])]) -> usize {
        self.storage.borrow().state.probe_frames(frames)
    }
    pub(crate) fn is_active(&self) -> bool {
        !self.storage.borrow().state.graph().is_empty()
    }
}
impl PatchHost for PatchHostBox {
    fn pre_voice(&self) -> PreVoiceOverrides {
        self.storage.borrow().state.pre_voice()
    }
    fn process_frame(
        &self,
        cv: &CvFrame,
        bpm: f64,
        rate: f32,
        lanes: &mut [[f32; 2]; NUM_LANES],
        kit: [f32; 2],
        bank: &SampleBank,
        extended: Option<&dyn ExtendedMemory>,
    ) -> [f32; 2] {
        self.process_frame_with_morph(cv, bpm, rate, lanes, kit, bank, extended, None)
    }
    fn process_frame_with_morph(
        &self, cv: &CvFrame, bpm: f64, rate: f32,
        lanes: &mut [[f32; 2]; NUM_LANES], kit: [f32; 2], bank: &SampleBank,
        extended: Option<&dyn ExtendedMemory>,
        morph: leviathan_core::morph_compiled::MorphInput<'_>,
    ) -> [f32; 2] {
        self.process_frame_with_memory(cv, bpm, rate, lanes, kit, bank, extended, morph, None)
    }
    fn process_frame_with_memory(
        &self, cv: &CvFrame, bpm: f64, rate: f32,
        lanes: &mut [[f32; 2]; NUM_LANES], kit: [f32; 2], bank: &SampleBank,
        extended: Option<&dyn ExtendedMemory>,
        morph: leviathan_core::morph_compiled::MorphInput<'_>,
        memory: Option<&dyn leviathan_dsp::droid_memory_bank::Host>,
    ) -> [f32; 2] {
        let mut storage = self.storage.borrow_mut();
        let Storage {
            state,
            rows,
            loop_storage,
            delay_storage,
        } = &mut *storage;
        let mut plugins = self.plugins.borrow_mut();
        for (node, stage) in plugins.stages.iter().flatten() {
            state.set_plugin_return(*node, Some(stage.output()));
        }
        let aux = state.step_frame_with_storage_and_memory(
            cv, bpm, rate, lanes, kit, bank, extended, rows, loop_storage, delay_storage, morph, memory, None,
        );
        let transport = Transport { bpm, beat: cv.beat, playing: cv.run_v > 2.5 };
        for (node, stage) in plugins.stages.iter_mut().flatten() {
            stage.push(state.plugin_send(*node), transport);
        }
        aux
    }
    /// Stores this frame's shader return for `PatchSource::ShaderReturn`, then
    /// runs the frame on the usual path (the canvas handling is unchanged).
    fn process_frame_with_return(
        &self, cv: &CvFrame, bpm: f64, rate: f32,
        lanes: &mut [[f32; 2]; NUM_LANES], kit: [f32; 2], bank: &SampleBank,
        extended: Option<&dyn ExtendedMemory>,
        morph: leviathan_core::morph_compiled::MorphInput<'_>,
        memory: Option<&dyn leviathan_dsp::droid_memory_bank::Host>,
        canvas: Option<&dyn leviathan_dsp::spectral_canvas::SpectralCanvasHost>,
        shader_return: Option<leviathan_dsp::bytebus_lab::BusSignal>,
    ) -> [f32; 2] {
        self.storage.borrow_mut().state.set_shader_return(shader_return);
        self.process_frame_with_canvas(cv, bpm, rate, lanes, kit, bank, extended, morph, memory, canvas)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchSource};
    #[test]
    fn a_plugin_joins_the_patch_and_is_handed_back_when_removed() {
        let host = PatchHostBox::new(48000.0);
        let (producer, mut returned) = rtrb::RingBuffer::new(4);
        host.set_plugin_return(producer);
        let mut graph = PatchGraph { node_count: 1, cable_count: 2, aux_gain: 1.0, ..Default::default() };
        graph.nodes[0].id = 9;
        graph.nodes[0].module = leviathan_dsp::patchbay::PatchModule::Plugin;
        graph.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 9, port: 0 },
        };
        graph.cables[1] = PatchCable {
            source: PatchSource::NodeOut { node_id: 9, port: 0 }, dest: PatchDest::MasterAuxReturn,
        };
        host.set_graph(&graph).unwrap();
        let bank = SampleBank::new();
        let run = |frames: usize| {
            let mut last = [0.0; 2];
            for _ in 0..frames {
                let mut lanes = [[0.0; 2]; NUM_LANES];
                lanes[0] = [0.5, -0.25];
                last = host.process_frame(&CvFrame::default(), 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None);
            }
            last
        };
        let through = run(1);
        assert!(through[0] > 0.0, "an unloaded plugin passes audio through");

        let (mut plugin, stage) = leviathan_plugins::load_test_gain(None);
        assert!(plugin.set(0, 2.0));
        host.install_plugin(9, Box::new(stage));
        assert_eq!(run(leviathan_plugins::BLOCK), [0.0; 2]);
        assert_eq!(run(1), through.map(|x| x * 2.0));

        host.remove_plugin(9);
        assert_eq!(run(1), through);
        assert!(plugin.stage_alive(), "not closed on the audio side");
        drop(returned.pop().unwrap());
        assert!(!plugin.stage_alive());
    }
    #[test]
    fn rejected_graph_disarms_old_audio_and_reports_reason() {
        let host = PatchHostBox::new(48000.0);
        let mut g = PatchGraph::default();
        g.cable_count = 1;
        g.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(0),
            dest: PatchDest::MasterAuxReturn,
        };
        host.set_graph(&g).unwrap();
        assert!(host.is_active());
        g.cables[0].source = PatchSource::TransportFill;
        assert!(host.set_graph(&g).is_err());
        assert!(!host.is_active());
        assert!(host.telemetry().runtime_error.is_some());
        let error = host.telemetry().runtime_error;
        host.reset_transport();
        assert_eq!(host.telemetry().runtime_error, error);
        g.cables[0].source = PatchSource::LaneAudio(0);
        host.set_graph(&g).unwrap();
        assert!(host.is_active());
        assert_eq!(host.telemetry().runtime_error, None);
    }
}
