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
use leviathan_plugins::{Stage, Transport, Voice};
use std::cell::RefCell;

#[path = "patch_alignment.rs"]
mod alignment;
pub(crate) const MAX_STAGE: usize = alignment::MAX_STAGE;
pub(crate) const MAX_LATENCY: usize = alignment::CAPACITY;

struct Storage {
    alignment: alignment::Alignment,
    state: Box<PatchState>,
    rows: Box<[SeanceRow]>,
    loop_storage: Box<[[f32; 2]]>,
    delay_storage: Box<[[f32; 2]]>,
}
#[derive(Default)]
struct Plugins {
    epoch: Option<u64>,
    /// Where the song last was. A stopped tracker reports beat zero, which would
    /// throw every automated control back to its opening value.
    beat: f64,
    stages: [Option<(u16, Box<Stage>)>; MAX_PLUGIN_SLOTS],
}
impl Plugins {
    fn plan(&self, storage: &mut Storage) {
        storage.alignment.plan(storage.state.graph(), |id| {
            self.stages.iter().flatten().find(|(node, _)| *node == id)
                .map_or(0, |(_, stage)| stage.latency() as usize)
        });
    }
}
pub(crate) struct PatchHostBox {
    plugins: RefCell<Plugins>,
    storage: RefCell<Storage>,
    cable_key: std::cell::Cell<u64>,
    /// Audible lanes, and lanes retriggered from outside the score.
    lanes: std::cell::Cell<(u8, u8)>,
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
            lanes: std::cell::Cell::new((u8::MAX, 0)),
            storage: RefCell::new(Storage { state, rows, loop_storage, delay_storage, alignment: alignment::Alignment::new() }),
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
                self.plugins.borrow().plan(&mut storage);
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
                storage.alignment.reset();
                Err(e)
            }
        }
    }
    pub(crate) fn failed_plugin(&self) -> Option<u16> {
        self.plugins.borrow().stages.iter().flatten()
            .find_map(|(id, stage)| stage.failed().then_some(*id))
    }
    pub(crate) fn install_plugin(&self, node: u16, stage: Box<Stage>) {
        self.remove_plugin(node);
        let mut plugins = self.plugins.borrow_mut();
        match plugins.stages.iter_mut().find(|slot| slot.is_none()) {
            Some(slot) => *slot = Some((node, stage)),
            None => stage.retire(),
        }
        plugins.plan(&mut self.storage.borrow_mut());
    }
    pub(crate) fn remove_plugin(&self, node: u16) {
        self.retire_plugins(|id| id == node);
    }
    pub(crate) fn remove_all_plugins(&self) {
        self.retire_plugins(|_| true);
    }
    fn retire_plugins(&self, matches: impl Fn(u16) -> bool) {
        let mut plugins = self.plugins.borrow_mut();
        let mut changed = false;
        for i in 0..MAX_PLUGIN_SLOTS {
            if plugins.stages[i].as_ref().is_some_and(|(id, _)| matches(*id)) {
                if let Some((_, stage)) = plugins.stages[i].take() {
                    changed = true;
                    stage.retire();
                }
            }
        }
        if changed { plugins.plan(&mut self.storage.borrow_mut()); }
    }
    pub(crate) fn reset_transport(&self) {
        self.storage.borrow_mut().alignment.reset();
        self.plugins.borrow_mut().epoch = None;
        self.plugins.borrow_mut().beat = 0.0;
        for (_, stage) in self.plugins.borrow_mut().stages.iter_mut().flatten() {
            stage.reset();
        }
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
            scope.shield = storage.state.shield_frame();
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
    /// Delay and reset generation of the dry lanes, for the parallel Rack score queue.
    pub(crate) fn rack_timing(&self) -> (usize, u64) {
        let storage = self.storage.borrow();
        let delay = if storage.state.graph().is_empty() { 0 } else { storage.alignment.latency() };
        (delay, storage.alignment.generation)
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
    fn set_lane_state(&self, audible: u8, retrigger: u8) { self.lanes.set((audible, retrigger)); }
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
            alignment,
        } = &mut *storage;
        let mut plugins = self.plugins.borrow_mut();
        if plugins.epoch.replace(cv.transport_epoch).is_some_and(|old| old != cv.transport_epoch) {
            alignment.reset();
            for (_, stage) in plugins.stages.iter_mut().flatten() { stage.reset(); }
        }
        for (node, stage) in plugins.stages.iter().flatten() {
            state.set_plugin_return(*node, Some(stage.output()));
            // A lane given to a plugin no longer plays its built-in voice.
            if stage.lanes() != 0 && state.plugin_active(*node) {
                for (lane, audio) in lanes.iter_mut().enumerate() {
                    if stage.lanes() & (1 << lane) != 0 { *audio = [0.0; 2]; }
                }
            }
        }
        let aux = state.step_frame_aligned(
            cv, bpm, rate, lanes, kit, bank, extended, rows, loop_storage, delay_storage, morph, memory, None,
            |line, input| alignment.tick(line, input),
        );
        let playing = cv.run_v > 2.5;
        if playing { plugins.beat = cv.beat; }
        let transport = Transport { bpm, beat: plugins.beat, playing };
        for (node, stage) in plugins.stages.iter_mut().flatten() {
            if stage.takes_notes() {
                let jacks = state.plugin_note(*node);
                stage.play(0, Voice {
                    pitch_v: jacks.pitch_v, gate: jacks.gate,
                    velocity_v: jacks.velocity_v, retrigger: jacks.retrigger,
                });
                let (audible, retrigger) = self.lanes.get();
                let playing = if state.plugin_active(*node) { stage.lanes() & audible } else { 0 };
                for lane in 0..NUM_LANES {
                    let bit = 1 << lane;
                    stage.play(1 + lane, Voice {
                        pitch_v: cv.pitch_v[lane],
                        gate: playing & bit != 0 && cv.gate_v[lane] > 2.5 && cv.velocity_v[lane] > 0.0,
                        velocity_v: cv.velocity_v[lane],
                        retrigger: (cv.retrigger_mask | retrigger) & bit != 0,
                    });
                }
            }
            stage.push_with_cv(state.plugin_send(*node), transport, state.plugin_cv(*node));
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
        assert_eq!(run(plugin.latency() as usize), [0.0; 2]);
        assert_eq!(run(1), through.map(|x| x * 2.0));

        host.reset_transport();
        assert_eq!(run(plugin.latency() as usize), [0.0; 2]);
        assert_eq!(run(1), through.map(|x| x * 2.0));
        host.remove_plugin(9);
        assert_eq!(run(1), through);
        assert!(plugin.stage_alive(), "not closed on the audio side");
        assert!(plugin.collect_retired());
        assert!(!plugin.stage_alive());
    }
    #[test]
    fn automation_keeps_its_place_when_the_song_stops() {
        let (plugin, mut stage) = leviathan_plugins::load_test_gain(None);
        stage.add_curve(plugin.params()[0].id, vec![(0.0, 0.5), (4.0, 1.5)]).unwrap();
        let host = PatchHostBox::new(48000.0);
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
        host.install_plugin(9, Box::new(stage));
        let bank = SampleBank::new();
        let run = |beat, run_v| {
            let mut last = [0.0; 2];
            for _ in 0..512 {
                let mut lanes = [[0.0; 2]; NUM_LANES];
                lanes[0] = [0.5; 2];
                last = host.process_frame(&CvFrame { beat, run_v, ..Default::default() }, 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None);
            }
            last
        };
        let (early, late) = (run(0.0, 10.0), run(8.0, 10.0));
        assert!((late[0] / early[0] - 3.0).abs() < 1e-4);
        assert_eq!(run(0.0, 0.0), late, "stopping must not move the control");
        host.reset_transport();
        assert_eq!(run(0.0, 0.0), early, "rewinding does");
    }

    #[test]
    fn two_effects_line_up_with_one_effect_and_dry_on_both_returns() {
        use leviathan_dsp::patchbay::{PatchModule, LaneReturnMode};
        let (first, a) = leviathan_plugins::load_test_gain(None);
        let (second, b) = leviathan_plugins::load_test_gain(None);
        let host = PatchHostBox::new(48000.0);
        let mut g = PatchGraph { node_count: 2, cable_count: 6, aux_gain: 1., ..Default::default() };
        g.lane_return_modes[0] = LaneReturnMode::Sum;
        for (idx, id) in [8, 3].into_iter().enumerate() {
            g.nodes[idx].id = id;
            g.nodes[idx].module = PatchModule::Plugin;
        }
        let out = |node_id| PatchSource::NodeOut { node_id, port: 0 };
        let input = |node_id| PatchDest::NodeIn { node_id, port: 0 };
        let lane = PatchSource::LaneAudio(0);
        // The direct wire into the second effect must wait for the first.
        g.cables[..6].copy_from_slice(&[
            PatchCable { source: lane, dest: input(3) },
            PatchCable { source: out(3), dest: input(8) },
            PatchCable { source: lane, dest: input(8) },
            PatchCable { source: out(8), dest: PatchDest::LaneAudioReturn(0) },
            PatchCable { source: out(3), dest: PatchDest::MasterAuxReturn },
            PatchCable { source: lane, dest: PatchDest::MasterAuxReturn },
        ]);
        host.set_graph(&g).unwrap();
        host.install_plugin(3, Box::new(a));
        host.install_plugin(8, Box::new(b));
        let bank = SampleBank::new();
        for (bypass, delay) in [(false, first.latency() + second.latency()), (true, first.latency())] {
            host.reset_transport();
            g.nodes[0].bypassed = bypass;
            host.set_graph(&g).unwrap();
            for frame in 0..delay + 80 {
                let mut lanes = [[0.; 2]; NUM_LANES];
                if frame == 0 { lanes[0] = [0.125; 2]; lanes[1] = [-0.25; 2]; }
                let aux = host.process_frame(&CvFrame::default(), 120., 48000., &mut lanes, [0.; 2], &bank, None);
                let impulse = if frame == delay { 1. } else { 0. };
                assert_eq!(lanes[0], [0.375 * impulse; 2], "frame {frame}, bypass {bypass}");
                assert_eq!(lanes[1], [-0.25 * impulse; 2]);
                assert_eq!(aux, [0.25 * impulse; 2]);
            }
        }
    }
    #[test]
    fn lanes_and_jacks_play_an_instrument_in_time_with_dry_lanes() {
        use leviathan_dsp::patchbay::PatchModule;
        let (plugin, stage) = leviathan_plugins::load_test_synth(false);
        plugin.set_lanes(1 << 2);
        let host = PatchHostBox::new(48000.);
        let mut graph = PatchGraph { node_count: 1, cable_count: 3, aux_gain: 1., ..Default::default() };
        graph.nodes[0].id = 5;
        graph.nodes[0].module = PatchModule::Plugin;
        graph.cables[..3].copy_from_slice(&[
            PatchCable { source: PatchSource::NodeOut { node_id: 5, port: 0 }, dest: PatchDest::LaneAudioReturn(2) },
            PatchCable { source: PatchSource::LanePitch(0), dest: PatchDest::NodeIn { node_id: 5, port: 2 } },
            PatchCable { source: PatchSource::LaneGate(0), dest: PatchDest::NodeIn { node_id: 5, port: 3 } },
        ]);
        host.set_graph(&graph).unwrap();
        host.install_plugin(5, Box::new(stage));
        let bank = SampleBank::new();
        let delay = plugin.latency() as usize;
        // Each frame: does lane 3 play, does the jack play, is lane 3 audible?
        let play = |frames: usize, lane: bool, jack: bool, audible: u8, retrigger: u8| {
            let mut last = [[0.; 2]; NUM_LANES];
            for frame in 0..frames {
                let mut cv = CvFrame { run_v: 10., ..Default::default() };
                cv.pitch_v[2] = 1.;
                cv.velocity_v[2] = 5.;
                cv.gate_v[2] = if lane { 10. } else { 0. };
                cv.gate_v[0] = if jack { 10. } else { 0. };
                last = [[0.; 2]; NUM_LANES];
                last[1] = if lane { [0.5; 2] } else { [0.; 2] };
                last[2] = [0.25; 2];
                host.set_lane_state(audible, if frame == 0 { retrigger } else { 0 });
                host.process_frame(&cv, 120., 48000., &mut last, [0.; 2], &bank, None);
            }
            last
        };
        let note = [72. / 128., 0.5];
        play(100, false, false, 255, 0);
        // The dry lane and the plugin start on the same frame, and lane 3's
        // own voice is gone.
        let before = play(delay, true, false, 255, 0);
        assert_eq!((before[1], before[2]), ([0.; 2], [0.; 2]));
        let after = play(1, true, false, 255, 0);
        assert_eq!((after[1], after[2]), ([0.5; 2], note));
        // A retrigger replaces the note instead of stacking a second one.
        assert_eq!(play(delay + 1, true, false, 255, 4)[2], note);
        assert_eq!(play(delay + 1, true, false, !4, 0)[2], [0.; 2], "a muted lane lets go");
        let both = play(delay + 1, true, true, 255, 0)[2];
        assert!((both[0] - 132. / 128.).abs() < 1e-6 && (both[1] - 1.3).abs() < 1e-6, "{both:?}");
        plugin.set_lanes(0);
        let jack = play(delay + 1, true, true, 255, 0)[2];
        assert_eq!(jack, [60. / 128. + 0.25, 0.8 + 0.25], "lane 3 has its own voice back");
        graph.nodes[0].bypassed = true;
        plugin.set_lanes(1 << 2);
        host.set_graph(&graph).unwrap();
        assert_eq!(play(delay + 1, true, false, 255, 0)[2], [0.25; 2], "bypass returns the built-in voice");
    }
    #[test]
    fn tracker_cv_modulates_gain_and_disconnect_releases_it() {
        let (mut plugin, stage) = leviathan_plugins::load_test_gain(None);
        assert!(plugin.modulate(Some((3, -0.25))));
        let host = PatchHostBox::new(48000.);
        let mut graph = PatchGraph { node_count: 1, cable_count: 3, aux_gain: 1., ..Default::default() };
        graph.nodes[0].id = 5;
        graph.nodes[0].module = leviathan_dsp::patchbay::PatchModule::Plugin;
        graph.cables[..3].copy_from_slice(&[
            PatchCable { source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 5, port: 0 } },
            PatchCable { source: PatchSource::NodeOut { node_id: 5, port: 0 }, dest: PatchDest::MasterAuxReturn },
            PatchCable { source: PatchSource::LaneVel(1), dest: PatchDest::NodeIn { node_id: 5, port: 1 } },
        ]);
        host.install_plugin(5, Box::new(stage));
        let bank = SampleBank::new();
        let mut cv = CvFrame::default();
        cv.velocity_v[1] = 10.;
        for (cables, expected) in [(3, 0.25), (2, 0.5)] {
            graph.cable_count = cables;
            host.set_graph(&graph).unwrap();
            let mut aux = [0.; 2];
            for _ in 0..=plugin.latency() {
                let mut lanes = [[0.; 2]; NUM_LANES];
                lanes[0] = [0.5; 2];
                aux = host.process_frame(&cv, 120., 48000., &mut lanes, [0.; 2], &bank, None);
            }
            assert_eq!(aux, [expected; 2]);
            assert_eq!(plugin.value(0), Some(1.));
        }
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
