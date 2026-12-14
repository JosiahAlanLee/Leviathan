use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use leviathan_core::NUM_LANES;
use leviathan_dsp::{CaptureSample, CaptureSamples, CaptureTap};
use rtrb::{Consumer, Producer, PushError, RingBuffer};

pub const MAX_CAPTURE_FRAMES: usize = 192_000;
pub const MAX_CAPTURE_BEATS: u8 = 16;

/// Timing reported by the audio worker, including an active external MIDI clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    pub sample_rate: u32,
    pub bpm: f64,
}

impl Timing {
    pub fn new(sample_rate: u32, bpm: f64) -> Option<Self> {
        (sample_rate > 0 && bpm.is_finite() && bpm > 0.0)
            .then_some(Self { sample_rate, bpm })
    }

    fn frames_for_beats(self, beats: f64) -> f64 {
        (beats * 60.0 / self.bpm * f64::from(self.sample_rate)).ceil()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub requested_seconds: f64,
    pub capacity_seconds: f64,
    pub fits: bool,
}

impl Plan {
    pub fn new(beats: u8, timing: Option<Timing>) -> Option<Self> {
        let timing = timing?;
        let timing = Timing::new(timing.sample_rate, timing.bpm)?;
        if !(1..=MAX_CAPTURE_BEATS).contains(&beats) {
            return None;
        }
        let requested_seconds = f64::from(beats) * 60.0 / timing.bpm;
        if !requested_seconds.is_finite() {
            return None;
        }
        Some(Self {
            requested_seconds,
            capacity_seconds: MAX_CAPTURE_FRAMES as f64 / f64::from(timing.sample_rate),
            fits: timing.frames_for_beats(f64::from(beats)) <= MAX_CAPTURE_FRAMES as f64,
        })
    }
}

#[derive(Debug)]
pub struct Take {
    generation: u64,
    pub rate: u32,
    pub frames: Vec<[i16; 2]>,
}

impl Take {
    pub fn new(rate: u32, frames: Vec<[i16; 2]>) -> Option<Arc<Self>> {
        static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
        if rate == 0 || frames.is_empty() || frames.len() > MAX_CAPTURE_FRAMES {
            return None;
        }
        Some(Arc::new(Self {
            generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
            rate,
            frames,
        }))
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn sample(&self) -> CaptureSample<'_> {
        CaptureSample {
            generation: self.generation,
            rate: self.rate,
            frames: &self.frames,
        }
    }
}

/// Audio-side references. The UI retains the final Arc of every installed take.
#[derive(Default)]
pub struct TakeBank {
    current: Option<Arc<Take>>,
    previous: [Option<Arc<Take>>; NUM_LANES],
}

impl TakeBank {
    pub fn install(&mut self, current: Option<Arc<Take>>, used: [Option<u64>; NUM_LANES]) {
        let old = std::mem::replace(&mut self.current, current);
        self.previous = used.map(|generation| {
            let generation = generation?;
            if self
                .current
                .as_ref()
                .is_some_and(|take| take.generation == generation)
            {
                return None;
            }
            old.iter()
                .chain(self.previous.iter().flatten())
                .find(|take| take.generation == generation)
                .cloned()
        });
    }

    pub fn release_unused(&mut self, used: [Option<u64>; NUM_LANES]) {
        for slot in &mut self.previous {
            if slot
                .as_ref()
                .is_some_and(|take| !used.contains(&Some(take.generation)))
            {
                *slot = None;
            }
        }
    }

    pub fn samples(&self) -> CaptureSamples<'_> {
        CaptureSamples {
            convolution: None,
            clip_lanes: None,
            kit: None,
            extended_sampler: None,
            sampler_window: Default::default(),
            release_tails: None,
            splice_storage: None,
            patch_host: None,
            droid_memory: None,
            cz5000: None,
            ion: None,
            canvas: None,
            current: self.current.as_deref().map(Take::sample),
            previous: self
                .previous
                .each_ref()
                .map(|take| take.as_deref().map(Take::sample)),
            ot2_frame: None,
            shader_return: None,
        }
    }
}

pub struct Request {
    project: u64,
    tap: CaptureTap,
    beats: u8,
    timing: Timing,
    frames: Vec<[i16; 2]>,
    written: usize,
}

pub enum Outcome {
    Complete(u32),
    Cancelled,
    Full,
    CapacityChanged,
    TimingChanged,
}

pub struct CaptureResult {
    pub project: u64,
    pub outcome: Outcome,
    pub frames: Vec<[i16; 2]>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Idle,
    Armed,
    Recording,
}

pub struct CapturePort {
    request: Producer<Request>,
    result: Consumer<CaptureResult>,
    in_flight: bool,
}

impl CapturePort {
    pub fn busy(&self) -> bool {
        self.in_flight
    }

    /// Allocate the recording buffer on the UI thread before queuing the arm command.
    pub fn request(
        &mut self,
        project: u64,
        tap: CaptureTap,
        beats: u8,
        timing: Option<Timing>,
    ) -> bool {
        if self.in_flight || self.request.is_abandoned()
            || !Plan::new(beats, timing).is_some_and(|plan| plan.fits)
        {
            return false;
        }
        let timing = timing.expect("the capture plan validated timing");
        let mut frames = Vec::with_capacity(MAX_CAPTURE_FRAMES);
        // Touch each page on the UI thread. The callback only overwrites existing frames.
        frames.resize_with(MAX_CAPTURE_FRAMES, || std::hint::black_box([0; 2]));
        let sent = self
            .request
            .push(Request {
                project,
                tap,
                beats,
                timing,
                frames,
                written: 0,
            })
            .is_ok();
        self.in_flight = sent;
        sent
    }

    pub fn poll(&mut self) -> Option<CaptureResult> {
        let result = self.result.pop().ok()?;
        self.in_flight = false;
        Some(result)
    }
}

pub struct Recorder {
    request: Consumer<Request>,
    result: Producer<CaptureResult>,
    active: Option<Request>,
    pending: Option<CaptureResult>,
    start_beat: Option<f64>,
    end_beat: Option<f64>,
}

impl Recorder {
    pub fn channel() -> (CapturePort, Self) {
        let (request_tx, request_rx) = RingBuffer::new(1);
        let (result_tx, result_rx) = RingBuffer::new(1);
        (
            CapturePort {
                request: request_tx,
                result: result_rx,
                in_flight: false,
            },
            Self {
                request: request_rx,
                result: result_tx,
                active: None,
                pending: None,
                start_beat: None,
                end_beat: None,
            },
        )
    }

    pub fn arm(&mut self, project: u64) {
        if self.active.is_some() || self.pending.is_some() {
            return;
        }
        self.active = self.request.pop().ok();
        if self
            .active
            .as_ref()
            .is_some_and(|request| request.project != project)
        {
            self.cancel();
        }
    }

    pub fn cancel(&mut self) {
        self.finish(Outcome::Cancelled);
    }

    pub fn stage(&self) -> Stage {
        if self.end_beat.is_some() {
            Stage::Recording
        } else if self.active.is_some() {
            Stage::Armed
        } else {
            Stage::Idle
        }
    }

    pub fn beats_left(&self, beat: f64) -> Option<f64> {
        self.end_beat.or(self.start_beat).map(|target| (target - beat).max(0.0))
    }

    pub fn tap(
        &mut self,
        beat: f64,
        previous_beat: Option<f64>,
        playing: bool,
        timing: Option<Timing>,
    ) -> Option<CaptureTap> {
        let request = self.active.as_ref()?;
        let Some(timing) = timing.and_then(|t| Timing::new(t.sample_rate, t.bpm)) else {
            self.finish(Outcome::TimingChanged);
            return None;
        };
        if timing != request.timing {
            // The UI estimate can become stale before the callback sees ArmCapture,
            // or tempo can change mid-take. Never truncate a take into its target.
            if request.written > 0 && timing.sample_rate != request.timing.sample_rate {
                self.finish(Outcome::TimingChanged);
                return None;
            }
            let remaining = self.end_beat
                .map_or(f64::from(request.beats), |end| (end - beat).max(0.0));
            if timing.frames_for_beats(remaining) > (request.frames.len() - request.written) as f64 {
                self.finish(Outcome::CapacityChanged);
                return None;
            }
            self.active.as_mut().expect("active capture").timing = timing;
        }
        let request = self.active.as_ref().expect("active capture");
        if !playing {
            if self.start_beat.is_some() {
                self.cancel();
            }
            return None;
        }
        let start = *self.start_beat.get_or_insert_with(|| {
            let boundary = beat as u64 as f64;
            if previous_beat.is_some_and(|previous| previous < boundary) {
                boundary
            } else {
                beat.ceil()
            }
        });
        if beat < start {
            return None;
        }
        let end = *self
            .end_beat
            .get_or_insert(start + f64::from(request.beats));
        if beat >= end {
            self.finish(Outcome::Complete(timing.sample_rate));
            return None;
        }
        if request.written == request.frames.len() {
            self.finish(Outcome::Full);
            return None;
        }
        Some(request.tap)
    }

    pub fn push(&mut self, sample: [f32; 2]) {
        if let Some(request) = &mut self.active {
            // The tap checks the frame bound before rendering this sample.
            request.frames[request.written] = sample.map(|value| (value * 32768.0) as i16);
            request.written += 1;
        }
    }

    fn finish(&mut self, outcome: Outcome) {
        if let Some(mut request) = self.active.take() {
            self.start_beat = None;
            self.end_beat = None;
            request.frames.truncate(request.written);
            self.pending = Some(CaptureResult {
                project: request.project,
                outcome,
                frames: request.frames,
            });
            self.flush();
        }
    }

    pub fn flush(&mut self) {
        if let Some(result) = self.pending.take() {
            if let Err(PushError::Full(result)) = self.result.push(result) {
                self.pending = Some(result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(bpm: f64) -> Option<Timing> {
        Timing::new(48_000, bpm)
    }

    #[test]
    fn preflight_uses_device_rate_and_rejects_unknown_or_excess_duration_before_arming() {
        for (rate, beats, bpm, fits) in [
            (44_100, 8, 120.0, true), (44_100, 9, 120.0, false),
            (48_000, 16, 120.0, false), (48_000, 8, 120.0, true),
            (48_000, 4, 60.0, true), (96_000, 4, 120.0, true),
            (96_000, 5, 120.0, false), (192_000, 2, 120.0, true),
        ] {
            let plan = Plan::new(beats, Timing::new(rate, bpm)).unwrap();
            assert_eq!(plan.fits, fits, "{rate} Hz, {beats} beats, {bpm} BPM");
            assert_eq!(plan.capacity_seconds, MAX_CAPTURE_FRAMES as f64 / f64::from(rate));
            assert_eq!(plan.requested_seconds, f64::from(beats) * 60.0 / bpm);
        }
        let (mut port, mut recorder) = Recorder::channel();
        for timing in [None, Timing::new(0, 120.0), Timing::new(48_000, 0.0),
            Timing::new(48_000, -10.0), Timing::new(48_000, f64::NAN),
            Timing::new(48_000, f64::INFINITY), Timing::new(48_000, f64::MIN_POSITIVE)]
        {
            assert!(!port.request(1, CaptureTap::Bend, 16, timing));
            assert!(!port.busy());
            recorder.arm(1);
            assert_eq!(recorder.stage(), Stage::Idle);
        }
        assert!(!port.request(1, CaptureTap::Bend, 16, timing(120.0)));
        for beats in [0, MAX_CAPTURE_BEATS + 1, u8::MAX] {
            assert!(!port.request(1, CaptureTap::Bend, beats, timing(120.0)));
        }
        assert!(port.request(1, CaptureTap::Bend, 4, timing(120.0)));
        assert!(port.busy());
    }

    #[test]
    fn stale_or_changed_timing_cancels_without_committing_a_partial_take() {
        let (mut port, mut recorder) = Recorder::channel();
        assert!(port.request(1, CaptureTap::Bend, 8, timing(120.0)));
        recorder.arm(1);
        assert_eq!(recorder.tap(0.0, None, false, timing(60.0)), None);
        let result = port.poll().unwrap();
        assert!(matches!(result.outcome, Outcome::CapacityChanged));
        assert!(result.frames.is_empty());

        for changed in [timing(60.0), Timing::new(96_000, 120.0), None] {
            assert!(port.request(1, CaptureTap::Bend, 8, timing(120.0)));
            recorder.arm(1);
            assert_eq!(recorder.tap(0.0, None, true, timing(120.0)), Some(CaptureTap::Bend));
            recorder.push([0.25, -0.5]);
            assert_eq!(recorder.tap(0.5, None, true, changed), None);
            let result = port.poll().unwrap();
            assert!(matches!(result.outcome, Outcome::CapacityChanged | Outcome::TimingChanged));
            assert_eq!(result.frames, [[8192, -16384]]);
            assert_eq!(recorder.stage(), Stage::Idle);
            assert!(!port.busy());
        }
    }

    #[test]
    fn fitting_tempo_change_keeps_beat_boundaries_and_stereo_samples() {
        let (mut port, mut recorder) = Recorder::channel();
        assert!(port.request(1, CaptureTap::Bend, 4, timing(120.0)));
        recorder.arm(1);
        for (frames, start, per_beat, bpm) in [(24_000, 0.0, 24_000.0, 120.0), (48_000, 1.0, 16_000.0, 180.0)] {
            for frame in 0..frames {
                assert_eq!(recorder.tap(start + f64::from(frame) / per_beat, None, true, timing(bpm)), Some(CaptureTap::Bend));
                recorder.push([0.25, -0.5]);
            }
        }
        assert_eq!(recorder.tap(4.0, None, true, timing(180.0)), None);
        let result = port.poll().unwrap();
        assert!(matches!(result.outcome, Outcome::Complete(48_000)));
        assert_eq!(result.frames.len(), 72_000);
        assert!(result.frames.iter().all(|&frame| frame == [8192, -16384]));
    }

    #[test]
    fn take_uses_half_open_beats_and_preserves_stereo_across_blocks() {
        let (mut port, mut recorder) = Recorder::channel();
        assert!(port.request(7, CaptureTap::Bend, 4, timing(120.0)));
        recorder.arm(7);
        assert_eq!(recorder.tap(0.25, None, true, timing(120.0)), None);
        for frame in 12_000..120_000 {
            let beat = f64::from(frame) / 24_000.0;
            if frame % 257 == 0 {
                recorder.flush();
            }
            if recorder.tap(beat, None, true, timing(120.0)).is_some() {
                recorder.push([0.25, -0.5]);
            }
        }
        assert_eq!(recorder.tap(5.0, None, true, timing(120.0)), None);
        let result = port.poll().unwrap();
        assert_eq!(result.project, 7);
        assert!(matches!(result.outcome, Outcome::Complete(48_000)));
        assert_eq!(result.frames.len(), 96_000);
        assert!(result.frames.iter().all(|&frame| frame == [8192, -16384]));
    }

    #[test]
    fn an_arm_on_the_first_sample_after_a_fractional_crossing_can_capture_that_beat() {
        let (mut port, mut recorder) = Recorder::channel();
        assert!(port.request(1, CaptureTap::Lane(0), 1, timing(120.0)));
        recorder.arm(1);
        assert_eq!(
            recorder.tap(1.00002, Some(0.99998), true, timing(120.0)),
            Some(CaptureTap::Lane(0))
        );
        recorder.push([0.2, 0.0]);
        assert_eq!(recorder.tap(2.00001, None, true, timing(120.0)), None);
        assert_eq!(port.poll().unwrap().frames.len(), 1);
    }

    #[test]
    fn cancellation_overflow_and_stale_project_return_buffers_and_allow_retry() {
        let (mut port, mut recorder) = Recorder::channel();
        assert!(port.request(1, CaptureTap::Lane(0), 1, timing(120.0)));
        recorder.arm(2);
        assert!(matches!(port.poll().unwrap().outcome, Outcome::Cancelled));
        assert!(port.request(2, CaptureTap::Bend, 4, timing(120.0)));
        recorder.arm(2);
        for _ in 0..MAX_CAPTURE_FRAMES {
            assert_eq!(
                recorder.tap(0.0, None, true, timing(120.0)),
                Some(CaptureTap::Bend)
            );
            recorder.push([0.0; 2]);
        }
        assert_eq!(recorder.tap(0.0, None, true, timing(120.0)), None);
        assert!(matches!(port.poll().unwrap().outcome, Outcome::Full));
        assert!(port.request(2, CaptureTap::Bend, 1, timing(120.0)));
        recorder.arm(2);
        recorder.cancel();
        assert!(matches!(port.poll().unwrap().outcome, Outcome::Cancelled));
    }
}
