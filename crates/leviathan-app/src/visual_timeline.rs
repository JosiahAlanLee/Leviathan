//! Audio-owned 60 Hz visual simulation inputs.
//!
//! The audio callback only copies into a bounded SPSC ring. It never waits for
//! presentation, allocates, or touches a GPU. Composition consumers must execute
//! every snapshot in order; a full ring invalidates that run until a new epoch.
//! Free rendering can discard these snapshots and retain its wall-clock pacing.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use leviathan_core::control::{ControlAction, ControlTarget, RunMode};
use leviathan_core::{CvFrame, NUM_LANES};
use leviathan_gpu::AudioScopeSnapshot;

pub const TICKS_PER_SECOND: u64 = 60;
pub const QUEUE_CAPACITY: usize = 256;
pub const MAX_TICKS_PER_PRESENTATION: usize = 8;

#[derive(Clone, Copy, Debug)]
pub struct VisualSnapshot {
    pub epoch: u64,
    pub tick: u64,
    pub sample_position: u64,
    pub sample_rate_hz: u32,
    pub cv: CvFrame,
    pub scope: AudioScopeSnapshot,
    pub reset: bool,
}

struct Status {
    epoch: AtomicU64,
    overflow_epoch: AtomicU64,
}

pub struct VisualProducer {
    queue: rtrb::Producer<VisualSnapshot>,
    status: Arc<Status>,
    source: Option<(RunMode, u64, u32)>,
    epoch: u64,
    last_position: Option<u64>,
    last_tick: Option<u64>,
    pending_reset: bool,
    pending_gates: [f32; NUM_LANES],
    invalid: bool,
}

pub struct VisualConsumer {
    queue: rtrb::Consumer<VisualSnapshot>,
    status: Arc<Status>,
}

pub fn channel() -> (VisualProducer, VisualConsumer) {
    channel_with_capacity(QUEUE_CAPACITY)
}

fn channel_with_capacity(capacity: usize) -> (VisualProducer, VisualConsumer) {
    let (send, receive) = rtrb::RingBuffer::new(capacity);
    let status = Arc::new(Status {
        epoch: AtomicU64::new(0),
        overflow_epoch: AtomicU64::new(u64::MAX),
    });
    (
        VisualProducer {
            queue: send, status: Arc::clone(&status), source: None, epoch: 0,
            last_position: None, last_tick: None, pending_reset: false,
            pending_gates: [0.0; NUM_LANES], invalid: false,
        },
        VisualConsumer { queue: receive, status },
    )
}

impl VisualProducer {
    /// Call once for every audio sample after updating the scope tap. The scope
    /// closure runs only at a due tick with ring space, never on every sample.
    /// `sample_position` is the playing transport sample count; it holds on pause.
    pub fn observe(
        &mut self,
        mode: RunMode,
        transport_epoch: u64,
        sample_position: u64,
        sample_rate_hz: u32,
        cv: CvFrame,
        scope: impl FnOnce() -> AudioScopeSnapshot,
    ) {
        let sample_rate_hz = sample_rate_hz.max(1);
        let source = (mode, transport_epoch, sample_rate_hz);
        if self.source != Some(source) || self.last_position.is_some_and(|last| sample_position < last) {
            self.epoch = self.epoch.wrapping_add(1);
            self.source = Some(source);
            self.last_position = None;
            self.last_tick = None;
            self.pending_reset = false;
            self.pending_gates = [0.0; NUM_LANES];
            self.invalid = false;
            self.status.epoch.store(self.epoch, Ordering::Release);
        }

        self.pending_reset |= cv.controls.values.iter().any(|value| {
            matches!(value.target, ControlTarget::Visual { .. }) && value.action == ControlAction::Reset
        });
        for (pending, gate) in self.pending_gates.iter_mut().zip(cv.gate_v) {
            *pending = pending.max(gate);
        }
        if cv.run_v <= 2.5 || self.invalid || self.last_position == Some(sample_position) { return; }

        // Missing audio observations cannot be reconstructed using the latest
        // CV/audio texture. Fail visibly instead of silently inventing history.
        if mode == RunMode::Composition
            && self.last_position.is_some_and(|last| sample_position != last.saturating_add(1))
        {
            self.invalidate();
            return;
        }
        self.last_position = Some(sample_position);
        let tick = sample_position.saturating_mul(TICKS_PER_SECOND) / u64::from(sample_rate_hz);
        if self.last_tick == Some(tick) { return; }

        if self.queue.slots() == 0 {
            if mode == RunMode::Composition { self.invalidate(); }
            // In Free, retain pending Reset/gates until space becomes available.
            return;
        }
        let mut snapshot_cv = cv;
        snapshot_cv.gate_v = self.pending_gates;
        let snapshot = VisualSnapshot {
            epoch: self.epoch, tick, sample_position, sample_rate_hz,
            cv: snapshot_cv, scope: scope(), reset: self.pending_reset,
        };
        // This is SPSC: after observing a free slot, only the consumer can make
        // more room. Failure is still handled without allocating or waiting.
        if self.queue.push(snapshot).is_err() {
            if mode == RunMode::Composition { self.invalidate(); }
            return;
        }
        self.last_tick = Some(tick);
        self.pending_reset = false;
        self.pending_gates = [0.0; NUM_LANES];
    }

    fn invalidate(&mut self) {
        self.invalid = true;
        self.status.overflow_epoch.store(self.epoch, Ordering::Release);
    }
}

impl VisualConsumer {
    pub fn epoch(&self) -> u64 { self.status.epoch.load(Ordering::Acquire) }
    pub fn overflowed(&self, epoch: u64) -> bool {
        self.status.overflow_epoch.load(Ordering::Acquire) == epoch
    }
    pub fn pop(&mut self) -> Option<VisualSnapshot> { self.queue.pop().ok() }
    pub fn pending(&self) -> usize { self.queue.slots() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_core::control::ControlValue;

    fn running(position: u64) -> CvFrame {
        CvFrame { run_v: 10.0, sample_position: position, ..CvFrame::default() }
    }

    #[test]
    fn audio_ticks_follow_sample_boundaries_without_fractional_rate_drift() {
        for rate in [44_100, 44_101, 48_000] {
            let (mut producer, mut consumer) = channel();
            let mut builds = 0;
            for position in 0..=u64::from(rate) {
                producer.observe(RunMode::Composition, 3, position, rate, running(position), || {
                    builds += 1;
                    AudioScopeSnapshot::default()
                });
            }
            assert_eq!(builds, 61);
            for tick in 0..=60 {
                let snapshot = consumer.pop().unwrap();
                assert_eq!(snapshot.tick, tick);
                assert_eq!(snapshot.sample_position, (tick * u64::from(rate)).div_ceil(60));
                assert_eq!(snapshot.sample_rate_hz, rate);
            }
            assert!(consumer.pop().is_none());
            assert!(!consumer.overflowed(consumer.epoch()));
        }
    }

    #[test]
    fn subframe_resets_and_gate_attacks_survive_until_the_next_fixed_tick() {
        let (mut producer, mut consumer) = channel();
        for position in 0..=800 {
            let mut cv = running(position);
            if position == 123 {
                cv.gate_v[0] = 10.0;
                cv.controls.values[0] = ControlValue { target: ControlTarget::Visual { parameter: 1 },
                    action: ControlAction::Reset, ..ControlValue::default() };
            }
            producer.observe(RunMode::Composition, 1, position, 48_000, cv, AudioScopeSnapshot::default);
        }
        assert!(!consumer.pop().unwrap().reset);
        let frame = consumer.pop().unwrap();
        assert!(frame.reset);
        assert_eq!(frame.cv.gate_v[0], 10.0);
        assert_eq!(frame.cv.controls.values[0].action, ControlAction::None);
    }

    #[test]
    fn pause_holds_and_epoch_or_mode_changes_recover_an_overflow() {
        let (mut producer, mut consumer) = channel_with_capacity(2);
        for position in 0..=1600 {
            producer.observe(RunMode::Composition, 1, position, 48_000, running(position), AudioScopeSnapshot::default);
        }
        let failed_epoch = consumer.epoch();
        assert!(consumer.overflowed(failed_epoch));
        while consumer.pop().is_some() {}
        producer.observe(RunMode::Composition, 2, 0, 48_000, running(0), AudioScopeSnapshot::default);
        assert_ne!(consumer.epoch(), failed_epoch);
        assert!(!consumer.overflowed(consumer.epoch()));
        assert_eq!(consumer.pop().unwrap().tick, 0);
        let paused = CvFrame { sample_position: 0, ..CvFrame::default() };
        for _ in 0..100 {
            producer.observe(RunMode::Composition, 2, 0, 48_000, paused, || panic!("paused scope sampled"));
        }
        assert!(consumer.pop().is_none());
        let previous = consumer.epoch();
        producer.observe(RunMode::Free, 2, 0, 48_000, paused, AudioScopeSnapshot::default);
        assert_ne!(consumer.epoch(), previous);
    }

    #[test]
    fn composition_rejects_missing_audio_inputs_instead_of_filling_with_latest_cv() {
        let (mut producer, consumer) = channel();
        producer.observe(RunMode::Composition, 1, 0, 48_000, running(0), AudioScopeSnapshot::default);
        producer.observe(RunMode::Composition, 1, 1600, 48_000, running(1600), AudioScopeSnapshot::default);
        assert!(consumer.overflowed(consumer.epoch()));
    }
}
