use super::*;

#[derive(Default)]
struct FakeSink {
    messages: Vec<Vec<u8>>,
    attempts: usize,
    fail_attempt: Option<usize>,
}

impl Sink for FakeSink {
    fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.attempts += 1;
        if self.fail_attempt == Some(self.attempts) {
            return Err("injected MIDI send failure".into());
        }
        self.messages.push(bytes.to_vec());
        Ok(())
    }
}

fn packet(at: Instant, message: &[u8]) -> Packet {
    let mut bytes = [0; 3];
    bytes[..message.len()].copy_from_slice(message);
    Packet { generation: 1, at, bytes, len: message.len() as u8 }
}

fn connected(config: Config) -> (Controller, Producer) {
    let (mut controller, producer) = Controller::new();
    controller.test_connect();
    controller.arm(config).unwrap();
    (controller, producer)
}

fn notes_config() -> Config {
    Config { channels: [Some(0), None, None, None, None, None, None, None], ..Config::default() }
}

struct RecordedSink(Arc<Mutex<FakeSink>>);

impl Sink for RecordedSink {
    fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.0.lock().unwrap().send(bytes)
    }
}

struct AdvancingSink {
    record: RecordedSink,
    clock: std::rc::Rc<std::cell::Cell<Instant>>,
    next_delay: Duration,
}

impl Sink for AdvancingSink {
    fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        let result = self.record.send(bytes);
        self.clock.set(self.clock.get() + std::mem::take(&mut self.next_delay));
        result
    }
}

struct RestartingCleanupSink {
    record: RecordedSink,
    producer: Producer,
    restart_at: Instant,
    restart_on_release: bool,
}

impl Sink for RestartingCleanupSink {
    fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        let result = self.record.send(bytes);
        if result.is_ok() && self.restart_on_release && bytes == [0x80, 60, 0] {
            self.restart_on_release = false;
            let generation = self.producer.invalidate();
            assert!(self.producer.send(generation, self.restart_at, &[0xfa]));
            assert!(self.producer.send(generation, self.restart_at, &[0x90, 64, 100]));
        }
        result
    }
}

fn recorded_dispatch(fail_attempt: Option<usize>) -> (Option<Dispatch<RecordedSink>>, Arc<Mutex<FakeSink>>) {
    let record = Arc::new(Mutex::new(FakeSink { fail_attempt, ..FakeSink::default() }));
    (Some(Dispatch::new(RecordedSink(Arc::clone(&record)))), record)
}

fn pump(
    controller: &mut Controller,
    dispatch: &mut Option<Dispatch<RecordedSink>>,
    pending: &mut Option<Packet>,
    generation: &mut u64,
    now: Instant,
) -> Duration {
    deliver(controller.idle.as_mut().unwrap(), dispatch, pending, generation, &controller.shared, || now)
}

#[test]
fn startup_is_disarmed_and_requires_a_connected_configured_destination() {
    let (mut controller, producer) = Controller::new();
    assert!(!controller.status().armed);
    assert!(controller.status().connected.is_none());
    assert!(producer.snapshot().config.is_none());
    assert!(controller.arm(notes_config()).is_err());
    controller.test_connect();
    assert!(controller.arm(Config::default()).is_err());
    assert!(controller.arm(Config { offset_ms: 101, ..notes_config() }).is_err());
    assert!(controller.arm(Config {
        channels: [Some(16), None, None, None, None, None, None, None],
        ..Config::default()
    }).is_err());
    assert!(producer.snapshot().config.is_none());
}

#[test]
fn config_preserves_all_eight_routes_and_signed_offset_boundaries() {
    for offset_ms in [-100, -1, 0, 1, 100] {
        for clock in [false, true] {
            let config = Config {
                clock,
                channels: [None, Some(0), Some(15), Some(7), Some(1), Some(14), Some(8), Some(2)],
                offset_ms,
            };
            assert!(config.valid());
            assert_eq!(Config::unpack(config.packed()), config);
        }
    }
}

#[test]
fn start_and_continue_allow_one_millisecond_before_the_first_clock() {
    let at = Instant::now();
    for status in [0xfa, 0xfb] {
        let mut dispatch = Dispatch::new(FakeSink::default());
        dispatch.send(&packet(at, &[status]), || at).unwrap();
        let first = packet(at, &[0xf8]);
        assert_eq!(dispatch.deadline(&first), at + START_LEAD);
        assert!(!dispatch.stale(&first, at + START_LEAD));
        assert_eq!(dispatch.deadline(&packet(at, &[0x90, 60, 100])), at);
        dispatch.send(&first, || at + START_LEAD).unwrap();
        let second = packet(at + Duration::from_millis(20), &[0xf8]);
        assert_eq!(dispatch.deadline(&second), second.at);
        assert_eq!(dispatch.sink.messages, vec![vec![status], vec![0xf8]]);
    }
}

#[test]
fn a_full_clock_interval_of_lateness_is_rejected_instead_of_caught_up() {
    let at = Instant::now();
    let mut dispatch = Dispatch::new(FakeSink::default());
    dispatch.send(&packet(at, &[0xf8]), || at).unwrap();
    let next = packet(at + Duration::from_millis(20), &[0xf8]);
    assert!(!dispatch.stale(&next, at + Duration::from_millis(39)));
    assert!(dispatch.stale(&next, at + Duration::from_millis(40)));
    assert!(dispatch.stale(&next, at + Duration::from_millis(500)));
    assert_eq!(dispatch.sink.messages, vec![vec![0xf8]]);
}

#[test]
fn compressed_clock_delivery_is_rejected_even_when_the_next_deadline_is_due() {
    let at = Instant::now();
    let mut dispatch = Dispatch::new(FakeSink::default());
    dispatch.send(&packet(at, &[0xf8]), || at + Duration::from_millis(20)).unwrap();
    let next = packet(at + Duration::from_micros(20_500), &[0xf8]);
    assert!(dispatch.stale(&next, next.at));
    assert!(!dispatch.stale(&next, at + Duration::from_millis(21)));
}

#[test]
fn delayed_note_events_are_stale_at_the_delivery_limit() {
    let at = Instant::now();
    let dispatch = Dispatch::new(FakeSink::default());
    let on = packet(at, &[0x90, 60, 100]);
    assert!(!dispatch.stale(&on, at + MAX_LATENESS - Duration::from_nanos(1)));
    assert!(dispatch.stale(&on, at + MAX_LATENESS));
}

#[test]
fn ordinary_cleanup_balances_each_successful_note_on_and_stops_transport() {
    let at = Instant::now();
    let mut dispatch = Dispatch::new(FakeSink::default());
    for message in [&[0xfa][..], &[0x91, 60, 100], &[0x91, 60, 80], &[0x81, 60, 0]] {
        dispatch.send(&packet(at, message), || at).unwrap();
    }
    dispatch.sink.messages.clear();
    dispatch.cleanup(false).unwrap();
    assert_eq!(dispatch.sink.messages, vec![vec![0xfc], vec![0x81, 60, 0]]);
    assert_eq!(dispatch.notes[1][60], 0);
    assert!(!dispatch.clock_started);
    assert!(dispatch.first_clock_at.is_none());
    dispatch.sink.messages.clear();
    dispatch.cleanup(false).unwrap();
    assert!(dispatch.sink.messages.is_empty());
}

#[test]
fn zero_velocity_note_on_releases_the_recorded_key() {
    let at = Instant::now();
    let mut dispatch = Dispatch::new(FakeSink::default());
    dispatch.send(&packet(at, &[0x9f, 127, 127]), || at).unwrap();
    dispatch.send(&packet(at, &[0x9f, 127, 0]), || at).unwrap();
    dispatch.sink.messages.clear();
    dispatch.cleanup(false).unwrap();
    assert!(dispatch.sink.messages.is_empty());
    assert_eq!(dispatch.notes[15][127], 0);
}

#[test]
fn panic_releases_sustain_and_notes_before_channel_mode_recovery() {
    let at = Instant::now();
    let mut dispatch = Dispatch::new(FakeSink::default());
    dispatch.send(&packet(at, &[0x92, 60, 100]), || at).unwrap();
    dispatch.sink.messages.clear();
    dispatch.cleanup(true).unwrap();
    assert_eq!(dispatch.sink.messages, vec![
        vec![0xb2, 64, 0],
        vec![0x82, 60, 0],
        vec![0xb2, 123, 0],
        vec![0xb2, 120, 0],
    ]);
    assert!(dispatch.notes.iter().flatten().all(|&count| count == 0));
}

#[test]
fn failed_note_on_does_not_enter_the_cleanup_ledger() {
    let at = Instant::now();
    let mut dispatch = Dispatch::new(FakeSink { fail_attempt: Some(1), ..FakeSink::default() });
    assert!(dispatch.send(&packet(at, &[0x90, 60, 100]), || at).is_err());
    assert_eq!(dispatch.notes[0][60], 0);
    dispatch.cleanup(true).unwrap();
    assert!(dispatch.sink.messages.is_empty());
}

#[test]
fn failed_note_off_remains_owned_until_successful_cleanup() {
    let at = Instant::now();
    let mut dispatch = Dispatch::new(FakeSink { fail_attempt: Some(2), ..FakeSink::default() });
    dispatch.send(&packet(at, &[0x90, 60, 100]), || at).unwrap();
    assert!(dispatch.send(&packet(at, &[0x80, 60, 0]), || at).is_err());
    assert_eq!(dispatch.notes[0][60], 1);
    dispatch.cleanup(false).unwrap();
    assert_eq!(dispatch.notes[0][60], 0);
    assert_eq!(dispatch.sink.messages, vec![vec![0x90, 60, 100], vec![0x80, 60, 0]]);
}

#[test]
fn failed_stop_does_not_prevent_note_cleanup_and_can_be_retried() {
    let at = Instant::now();
    let mut dispatch = Dispatch::new(FakeSink { fail_attempt: Some(3), ..FakeSink::default() });
    dispatch.send(&packet(at, &[0xfa]), || at).unwrap();
    dispatch.send(&packet(at, &[0x90, 60, 100]), || at).unwrap();
    assert!(dispatch.cleanup(false).is_err());
    assert!(dispatch.clock_started);
    assert_eq!(dispatch.notes[0][60], 0);
    dispatch.cleanup(false).unwrap();
    assert_eq!(dispatch.sink.messages, vec![vec![0xfa], vec![0x90, 60, 100], vec![0x80, 60, 0], vec![0xfc]]);
}

#[test]
fn failed_cleanup_write_still_attempts_other_held_keys() {
    let at = Instant::now();
    let mut dispatch = Dispatch::new(FakeSink { fail_attempt: Some(3), ..FakeSink::default() });
    dispatch.send(&packet(at, &[0x90, 60, 100]), || at).unwrap();
    dispatch.send(&packet(at, &[0x90, 64, 100]), || at).unwrap();
    assert!(dispatch.cleanup(false).is_err());
    assert_eq!(dispatch.notes[0][60], 1);
    assert_eq!(dispatch.notes[0][64], 0);
    assert_eq!(dispatch.sink.attempts, 4);
    assert_eq!(dispatch.sink.messages.last().unwrap(), &[0x80, 64, 0]);
    dispatch.cleanup(false).unwrap();
    assert_eq!(dispatch.notes[0][60], 0);
    assert_eq!(dispatch.sink.messages.last().unwrap(), &[0x80, 60, 0]);
}

#[test]
fn disarm_and_rearm_reject_packets_from_the_previous_epoch() {
    let (mut controller, mut producer) = connected(notes_config());
    let at = Instant::now();
    let old = producer.snapshot().generation;
    assert!(producer.send(old, at, &[0x90, 60, 100]));
    controller.disarm();
    assert!(producer.snapshot().config.is_none());
    assert!(!producer.send(old, at, &[0x90, 61, 100]));
    controller.arm(notes_config()).unwrap();
    let new = producer.snapshot().generation;
    assert_ne!(old, new);
    assert!(!producer.send(old, at, &[0x90, 62, 100]));
    assert!(producer.send(new, at, &[0x90, 63, 100]));
    let events = controller.drain_for_test();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].generation, old);
    assert_eq!(events[1].generation, new);
    assert_eq!(events[1].bytes, vec![0x90, 63, 100]);
}

#[test]
fn queue_overflow_disarms_and_requests_cleanup_without_another_queue_slot() {
    let (mut controller, mut producer) = connected(notes_config());
    let at = Instant::now();
    let generation = producer.snapshot().generation;
    for _ in 0..QUEUE_CAPACITY {
        assert!(producer.send(generation, at, &[0x90, 60, 100]));
    }
    assert!(!producer.send(generation, at, &[0x80, 60, 0]));
    assert!(producer.snapshot().config.is_none());
    assert_ne!(producer.snapshot().generation, generation);
    assert_eq!(controller.status().fault, Some(Fault::QueueOverflow));
    assert!(producer.shared.panic.load(Ordering::Acquire));
    assert!(!producer.send(generation, at, &[0x90, 61, 100]));
    assert_eq!(controller.drain_for_test().len(), QUEUE_CAPACITY);
}

#[test]
fn invalid_wire_data_faults_before_entering_the_bounded_queue() {
    for message in [&[0x90, 128, 100][..], &[0x90, 60], &[0xf0, 1, 0xf7], &[0xc0, 1]] {
        let (mut controller, mut producer) = connected(notes_config());
        let generation = producer.snapshot().generation;
        assert!(!producer.send(generation, Instant::now(), message));
        assert_eq!(controller.status().fault, Some(Fault::InvalidMessage));
        assert!(!controller.status().armed);
        assert!(controller.drain_for_test().is_empty());
    }
}

#[test]
fn audio_heartbeat_timeout_uses_progress_or_arm_time_without_midi_events() {
    let (controller, producer) = Controller::new();
    let origin = producer.shared.origin;
    producer.shared.armed_ns.store(producer.shared.nanos(origin + Duration::from_millis(100)), Ordering::Release);
    producer.heartbeat(origin + Duration::from_millis(50));
    assert!(!producer.shared.audio_expired(origin + Duration::from_millis(600)));
    assert!(producer.shared.audio_expired(origin + Duration::from_millis(601)));
    producer.heartbeat(origin + Duration::from_millis(400));
    assert!(!producer.shared.audio_expired(origin + Duration::from_millis(900)));
    assert!(producer.shared.audio_expired(origin + Duration::from_millis(901)));
    assert!(controller.idle.as_ref().unwrap().is_empty());
}

#[test]
fn sender_discards_stale_pending_and_queued_epochs_before_delivering_current_work() {
    let (mut controller, mut producer) = connected(notes_config());
    let at = Instant::now();
    let old = producer.snapshot().generation;
    assert!(producer.send(old, at, &[0x90, 60, 100]));
    assert!(producer.send(old, at, &[0x90, 61, 100]));
    let mut pending = controller.idle.as_mut().unwrap().pop().ok();
    assert!(pending.is_some());
    controller.disarm();
    controller.arm(notes_config()).unwrap();
    let current = producer.snapshot().generation;
    assert!(producer.send(current, at, &[0x90, 62, 100]));
    next_current(controller.idle.as_mut().unwrap(), &mut pending, current, &controller.shared);
    let ready = pending.take().unwrap();
    assert_eq!(ready.generation, current);
    let mut dispatch = Dispatch::new(FakeSink::default());
    dispatch.send(&ready, || at).unwrap();
    assert_eq!(dispatch.sink.messages, vec![vec![0x90, 62, 100]]);
    assert!(controller.idle.as_ref().unwrap().is_empty());
}

#[test]
fn disarmed_sender_discards_even_matching_epoch_events() {
    let (mut controller, mut producer) = connected(notes_config());
    let generation = producer.snapshot().generation;
    let at = Instant::now();
    assert!(producer.send(generation, at, &[0x90, 60, 100]));
    assert!(producer.send(generation, at, &[0xf8]));
    let mut pending = controller.idle.as_mut().unwrap().pop().ok();
    // Disarm publishes armed=false before it advances the generation.
    controller.shared.armed.store(false, Ordering::Release);
    next_current(controller.idle.as_mut().unwrap(), &mut pending, generation, &controller.shared);
    assert!(pending.is_none());
    assert!(controller.idle.as_ref().unwrap().is_empty());
}

#[test]
fn sender_same_generation_arm_activation_keeps_the_new_start_and_note() {
    let (mut controller, mut producer) = connected(Config { clock: true, ..notes_config() });
    let now = Instant::now();
    producer.begin_block(now, Some(now));
    // Arming publishes the final generation before armed=true. A sender can
    // observe this intermediate state, then receive the first newly armed events.
    controller.shared.armed.store(false, Ordering::Release);
    let before_activation = producer.snapshot();
    assert!(before_activation.config.is_none());
    controller.shared.armed.store(true, Ordering::Release);
    assert!(producer.send(before_activation.generation, now, &[0xfa]));
    assert!(producer.send(before_activation.generation, now, &[0x90, 64, 100]));

    let mut pending = None;
    next_current(controller.idle.as_mut().unwrap(), &mut pending, before_activation.generation, &controller.shared);
    assert_eq!(pending.expect("activation must not discard the first Start").message(), &[0xfa]);
    let (mut dispatch, record) = recorded_dispatch(None);
    let mut generation = before_activation.generation;
    for _ in 0..2 {
        pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);
    }
    assert_eq!(record.lock().unwrap().messages, vec![vec![0xfa], vec![0x90, 64, 100]]);
    assert_eq!(generation, before_activation.generation);
    assert!(pending.is_none());
    assert!(controller.idle.as_ref().unwrap().is_empty());
    assert!(controller.status().armed);
    assert_eq!(controller.status().fault, None);
}

#[test]
fn full_stale_queue_is_drained_after_overflow_without_sending_old_notes() {
    let (mut controller, mut producer) = connected(notes_config());
    let generation = producer.snapshot().generation;
    let at = Instant::now();
    for _ in 0..QUEUE_CAPACITY {
        assert!(producer.send(generation, at, &[0x90, 60, 100]));
    }
    assert!(!producer.send(generation, at, &[0x80, 60, 0]));
    let snapshot = producer.snapshot();
    let mut pending = None;
    next_current(controller.idle.as_mut().unwrap(), &mut pending, snapshot.generation, &controller.shared);
    assert!(pending.is_none());
    assert!(controller.idle.as_ref().unwrap().is_empty());
}

#[test]
fn sender_liveness_watchdog_disarms_an_event_free_paused_stream() {
    let (mut controller, mut producer) = connected(notes_config());
    let armed_at = producer.shared.origin + Duration::from_nanos(producer.shared.armed_ns.load(Ordering::Acquire));
    check_audio_liveness(&producer.shared, armed_at + AUDIO_TIMEOUT);
    assert!(controller.status().armed);
    producer.begin_block(armed_at + Duration::from_millis(100), Some(armed_at + Duration::from_millis(105)));
    check_audio_liveness(&producer.shared, armed_at + Duration::from_millis(600));
    assert!(controller.status().armed);
    check_audio_liveness(&producer.shared, armed_at + Duration::from_millis(601));
    assert_eq!(controller.status().fault, Some(Fault::AudioStalled));
    assert!(!controller.status().armed);
    assert!(producer.shared.panic.load(Ordering::Acquire));
    assert!(controller.drain_for_test().is_empty());
}

#[test]
fn liveness_watchdog_does_not_fault_output_that_was_never_armed() {
    let (mut controller, producer) = Controller::new();
    check_audio_liveness(&producer.shared, producer.shared.origin + Duration::from_secs(10));
    assert_eq!(controller.status().fault, None);
    assert!(!producer.shared.panic.load(Ordering::Acquire));
}

#[test]
fn negative_offset_is_capped_to_buffer_lead_without_collapsing_event_spacing() {
    let (mut controller, mut producer) = connected(Config { clock: true, offset_ms: -100, ..Config::default() });
    let now = Instant::now();
    let playback_at = now + Duration::from_millis(5);
    producer.begin_block(now, Some(playback_at));
    let generation = producer.snapshot().generation;
    assert!(producer.send(generation, playback_at, &[0xf8]));
    assert!(producer.send(generation, playback_at + Duration::from_millis(20), &[0xf8]));
    let packets = controller.drain_for_test();
    assert_eq!(packets[0].at, now);
    assert_eq!(packets[1].at, now + Duration::from_millis(20));
    assert_eq!(packets[1].at.duration_since(packets[0].at), Duration::from_millis(20));
    assert!(controller.status().armed);
}

#[test]
fn achievable_negative_and_positive_offsets_preserve_the_requested_deadlines() {
    for offset_ms in [-2, 100] {
        let (mut controller, mut producer) = connected(Config { offset_ms, ..notes_config() });
        let now = Instant::now();
        let playback_at = now + Duration::from_millis(5);
        producer.begin_block(now, Some(playback_at));
        let generation = producer.snapshot().generation;
        assert!(producer.send(generation, playback_at, &[0x90, 60, 100]));
        assert!(producer.send(generation, playback_at + Duration::from_millis(20), &[0x80, 60, 0]));
        let packets = controller.drain_for_test();
        let expected = if offset_ms < 0 { playback_at - Duration::from_millis(2) } else { playback_at + Duration::from_millis(100) };
        assert_eq!(packets[0].at, expected);
        assert_eq!(packets[1].at, expected + Duration::from_millis(20));
    }
}

#[test]
fn delivery_watchdog_releases_a_held_note_without_any_further_audio_events() {
    let (mut controller, mut producer) = connected(notes_config());
    let now = Instant::now();
    producer.begin_block(now, Some(now));
    let mut generation = producer.snapshot().generation;
    let (mut dispatch, record) = recorded_dispatch(None);
    let mut pending = None;
    assert!(producer.send(generation, now, &[0x90, 60, 100]));
    assert_eq!(pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now), Duration::ZERO);
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now + Duration::from_millis(501));
    assert_eq!(controller.status().fault, Some(Fault::AudioStalled));
    assert!(!controller.status().armed);
    assert_eq!(record.lock().unwrap().messages, vec![
        vec![0x90, 60, 100], vec![0xb0, 64, 0], vec![0x80, 60, 0], vec![0xb0, 123, 0], vec![0xb0, 120, 0],
    ]);
    assert!(pending.is_none());
    assert!(controller.idle.as_ref().unwrap().is_empty());
}

#[test]
fn delivery_discards_overdue_clock_and_note_backlog_and_releases_held_notes() {
    let (mut controller, mut producer) = connected(Config { clock: true, ..notes_config() });
    let now = Instant::now();
    producer.begin_block(now, Some(now));
    let mut generation = producer.snapshot().generation;
    let (mut dispatch, record) = recorded_dispatch(None);
    let mut pending = None;
    for bytes in [&[0xfa][..], &[0xf8], &[0x90, 60, 100]] {
        assert!(producer.send(generation, now, bytes));
    }
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now + START_LEAD);
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now + START_LEAD);
    assert!(producer.send(generation, now + Duration::from_millis(20), &[0xf8]));
    assert!(producer.send(generation, now + Duration::from_millis(20), &[0x90, 61, 100]));
    assert!(producer.send(generation, now + Duration::from_millis(40), &[0xf8]));
    let stalled_until = now + Duration::from_millis(45);
    producer.begin_block(stalled_until, Some(stalled_until));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, stalled_until);
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, stalled_until);
    assert_eq!(controller.status().fault, Some(Fault::SenderStalled));
    assert!(!controller.status().armed);
    let log = record.lock().unwrap();
    assert_eq!(log.messages.iter().filter(|message| message.as_slice() == [0xf8]).count(), 1);
    assert!(log.messages.contains(&vec![0xfc]));
    assert!(log.messages.contains(&vec![0x80, 60, 0]));
    assert!(!log.messages.contains(&vec![0x90, 61, 100]));
    assert!(pending.is_none());
    assert!(controller.idle.as_ref().unwrap().is_empty());
}

#[test]
fn delivery_faults_a_late_note_without_clock_output() {
    let (mut controller, mut producer) = connected(notes_config());
    let now = Instant::now();
    producer.begin_block(now, Some(now));
    let mut generation = producer.snapshot().generation;
    let (mut dispatch, record) = recorded_dispatch(None);
    let mut pending = None;
    assert!(producer.send(generation, now, &[0x90, 60, 100]));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);
    assert!(producer.send(generation, now + Duration::from_millis(5), &[0x90, 61, 100]));
    let stalled_until = now + Duration::from_millis(60);
    producer.begin_block(stalled_until, Some(stalled_until));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, stalled_until);
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, stalled_until);
    assert_eq!(controller.status().fault, Some(Fault::SenderStalled));
    let log = record.lock().unwrap();
    assert!(!log.messages.contains(&vec![0x90, 61, 100]));
    assert!(log.messages.contains(&vec![0x80, 60, 0]));
}

#[test]
fn delivery_epoch_change_cancels_a_future_pending_note_and_keeps_new_events() {
    let (mut controller, mut producer) = connected(notes_config());
    let now = Instant::now();
    producer.begin_block(now, Some(now));
    let mut generation = producer.snapshot().generation;
    let (mut dispatch, record) = recorded_dispatch(None);
    let mut pending = None;
    assert!(producer.send(generation, now, &[0x90, 60, 100]));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);
    assert!(producer.send(generation, now + Duration::from_millis(100), &[0x90, 61, 100]));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);
    assert_eq!(pending.unwrap().message(), &[0x90, 61, 100]);
    let current = producer.invalidate();
    assert!(producer.send(current, now + Duration::from_millis(20), &[0x90, 62, 100]));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now + Duration::from_millis(5));
    assert_eq!(pending.unwrap().message(), &[0x90, 62, 100]);
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now + Duration::from_millis(20));
    assert_eq!(record.lock().unwrap().messages, vec![vec![0x90, 60, 100], vec![0x80, 60, 0], vec![0x90, 62, 100]]);
    assert!(controller.status().armed);
    assert_eq!(controller.status().fault, None);
    assert_eq!(generation, current);
}

#[test]
fn delivery_restart_during_generation_cleanup_preserves_the_new_start_and_note() {
    let (mut controller, mut producer) = connected(Config { clock: true, ..notes_config() });
    let now = Instant::now();
    let restart_at = now + Duration::from_millis(5);
    producer.begin_block(now, Some(now));
    let mut generation = producer.snapshot().generation;
    assert!(producer.send(generation, now, &[0x90, 60, 100]));
    let record = Arc::new(Mutex::new(FakeSink::default()));
    let mut dispatch = Some(Dispatch::new(RestartingCleanupSink {
        record: RecordedSink(Arc::clone(&record)),
        producer,
        restart_at,
        restart_on_release: true,
    }));
    let mut pending = None;
    deliver(controller.idle.as_mut().unwrap(), &mut dispatch, &mut pending, &mut generation, &controller.shared, || now);
    assert_eq!(record.lock().unwrap().messages, vec![vec![0x90, 60, 100]]);

    // The sender observes B before cleanup. The sink advances B to C while
    // releasing A's held note, exactly where a backend write can yield to audio.
    let intermediate = dispatch.as_mut().unwrap().sink.producer.invalidate();
    let wait = deliver(controller.idle.as_mut().unwrap(), &mut dispatch, &mut pending, &mut generation, &controller.shared, || restart_at);
    let current = dispatch.as_ref().unwrap().sink.producer.snapshot().generation;
    assert_ne!(current, intermediate);
    assert_eq!(wait, Duration::ZERO, "a cleanup-time restart must be reconsidered immediately");
    for _ in 0..2 {
        deliver(controller.idle.as_mut().unwrap(), &mut dispatch, &mut pending, &mut generation, &controller.shared, || restart_at);
    }
    assert_eq!(record.lock().unwrap().messages, vec![
        vec![0x90, 60, 100], vec![0x80, 60, 0], vec![0xfa], vec![0x90, 64, 100],
    ]);
    assert_eq!(generation, current);
    assert!(pending.is_none());
    assert!(controller.idle.as_ref().unwrap().is_empty());
    assert!(controller.status().armed);
    assert_eq!(controller.status().fault, None);
}

#[test]
fn delivery_generation_cleanup_preserves_a_current_future_pending_note() {
    let (mut controller, mut producer) = connected(notes_config());
    let now = Instant::now();
    let due = now + Duration::from_millis(20);
    producer.begin_block(now, Some(now));
    let mut generation = producer.snapshot().generation;
    let (mut dispatch, record) = recorded_dispatch(None);
    let mut pending = None;
    assert!(producer.send(generation, now, &[0x90, 60, 100]));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);

    let current = producer.invalidate();
    assert!(producer.send(current, due, &[0x90, 64, 100]));
    // A generation change can be detected just after the sender pops a packet.
    // That prefetched current packet must survive the subsequent old-note cleanup.
    pending = controller.idle.as_mut().unwrap().pop().ok();
    assert_eq!(pending.unwrap().generation, current);
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now + Duration::from_millis(5));
    let retained = pending.expect("cleanup must retain a future packet from the current generation");
    assert_eq!(retained.generation, current);
    assert_eq!(retained.at, due);
    assert_eq!(retained.message(), &[0x90, 64, 100]);
    assert_eq!(record.lock().unwrap().messages, vec![vec![0x90, 60, 100], vec![0x80, 60, 0]]);
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, due);
    assert_eq!(record.lock().unwrap().messages, vec![vec![0x90, 60, 100], vec![0x80, 60, 0], vec![0x90, 64, 100]]);
    assert!(pending.is_none());
    assert_eq!(generation, current);
    assert!(controller.status().armed);
    assert_eq!(controller.status().fault, None);
}

#[test]
fn delivery_send_failure_disconnects_and_attempts_cleanup_before_dropping_sink() {
    let (mut controller, mut producer) = connected(notes_config());
    let now = Instant::now();
    producer.begin_block(now, Some(now));
    let mut generation = producer.snapshot().generation;
    let (mut dispatch, record) = recorded_dispatch(Some(2));
    let mut pending = None;
    assert!(producer.send(generation, now, &[0x90, 60, 100]));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);
    assert!(producer.send(generation, now, &[0x80, 60, 0]));
    assert!(producer.send(generation, now, &[0x90, 61, 100]));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);
    assert!(dispatch.is_none());
    assert_eq!(controller.status().fault, Some(Fault::SendFailed));
    assert!(!controller.status().armed);
    assert!(controller.status().connected.is_none());
    assert!(controller.status().error.is_some());
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);
    let log = record.lock().unwrap();
    assert!(log.messages.contains(&vec![0x80, 60, 0]));
    assert!(!log.messages.contains(&vec![0x90, 61, 100]));
    assert!(controller.idle.as_ref().unwrap().is_empty());
}

#[test]
fn delivery_overflow_panics_the_actual_held_note_and_drops_unsent_attacks() {
    let (mut controller, mut producer) = connected(notes_config());
    let now = Instant::now();
    producer.begin_block(now, Some(now));
    let mut generation = producer.snapshot().generation;
    let (mut dispatch, record) = recorded_dispatch(None);
    let mut pending = None;
    assert!(producer.send(generation, now, &[0x90, 60, 100]));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);
    for _ in 0..QUEUE_CAPACITY {
        assert!(producer.send(generation, now, &[0x90, 61, 100]));
    }
    assert!(!producer.send(generation, now, &[0x80, 60, 0]));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);
    assert_eq!(controller.status().fault, Some(Fault::QueueOverflow));
    assert!(!controller.status().armed);
    assert_eq!(record.lock().unwrap().messages, vec![
        vec![0x90, 60, 100], vec![0xb0, 64, 0], vec![0x80, 60, 0], vec![0xb0, 123, 0], vec![0xb0, 120, 0],
    ]);
    assert!(pending.is_none());
    assert!(controller.idle.as_ref().unwrap().is_empty());
}

#[test]
fn delivery_rechecks_lateness_after_a_slow_cleanup() {
    use std::cell::Cell;

    let (mut controller, mut producer) = connected(notes_config());
    let now = Instant::now();
    producer.begin_block(now, Some(now));
    let mut generation = producer.snapshot().generation;
    let (mut dispatch, record) = recorded_dispatch(None);
    let mut pending = None;
    assert!(producer.send(generation, now, &[0x90, 60, 100]));
    pump(&mut controller, &mut dispatch, &mut pending, &mut generation, now);
    let current = producer.invalidate();
    assert!(producer.send(current, now + Duration::from_millis(10), &[0x90, 61, 100]));
    let calls = Cell::new(0);
    deliver(controller.idle.as_mut().unwrap(), &mut dispatch, &mut pending, &mut generation, &controller.shared, || {
        let call = calls.get();
        calls.set(call + 1);
        now + Duration::from_millis(if call == 0 { 5 } else { 70 })
    });
    assert_eq!(controller.status().fault, Some(Fault::SenderStalled));
    assert_eq!(record.lock().unwrap().messages, vec![vec![0x90, 60, 100], vec![0x80, 60, 0]]);
    assert!(pending.is_none());
}

#[test]
fn delivery_start_lead_begins_after_a_delayed_transport_write_completes() {
    use std::{cell::Cell, rc::Rc};

    for status in [0xfa, 0xfb] {
        let (mut controller, mut producer) = connected(Config { clock: true, ..Config::default() });
        let now = Instant::now();
        producer.begin_block(now, Some(now));
        let clock = Rc::new(Cell::new(now));
        let record = Arc::new(Mutex::new(FakeSink::default()));
        let mut dispatch = Some(Dispatch::new(AdvancingSink {
            record: RecordedSink(Arc::clone(&record)),
            clock: Rc::clone(&clock),
            next_delay: Duration::from_millis(20),
        }));
        let mut generation = producer.snapshot().generation;
        let mut pending = None;
        assert!(producer.send(generation, now, &[status]));
        assert!(producer.send(generation, now, &[0xf8]));
        deliver(controller.idle.as_mut().unwrap(), &mut dispatch, &mut pending, &mut generation, &controller.shared, || clock.get());
        assert_eq!(clock.get(), now + Duration::from_millis(20));
        assert_eq!(record.lock().unwrap().messages, vec![vec![status]]);
        deliver(controller.idle.as_mut().unwrap(), &mut dispatch, &mut pending, &mut generation, &controller.shared, || clock.get());
        assert_eq!(record.lock().unwrap().messages, vec![vec![status]]);
        clock.set(now + Duration::from_millis(20) + START_LEAD);
        deliver(controller.idle.as_mut().unwrap(), &mut dispatch, &mut pending, &mut generation, &controller.shared, || clock.get());
        assert_eq!(record.lock().unwrap().messages, vec![vec![status], vec![0xf8]]);
        assert_eq!(controller.status().fault, None);
    }
}

#[test]
fn delivery_rejects_clock_compression_after_a_delayed_clock_write_completes() {
    use std::{cell::Cell, rc::Rc};

    let (mut controller, mut producer) = connected(Config { clock: true, ..Config::default() });
    let now = Instant::now();
    producer.begin_block(now, Some(now));
    let clock = Rc::new(Cell::new(now));
    let record = Arc::new(Mutex::new(FakeSink::default()));
    let mut dispatch = Some(Dispatch::new(AdvancingSink {
        record: RecordedSink(Arc::clone(&record)),
        clock: Rc::clone(&clock),
        next_delay: Duration::ZERO,
    }));
    let mut generation = producer.snapshot().generation;
    let mut pending = None;
    assert!(producer.send(generation, now, &[0xfa]));
    assert!(producer.send(generation, now, &[0xf8]));
    assert!(producer.send(generation, now + Duration::from_millis(20), &[0xf8]));
    deliver(controller.idle.as_mut().unwrap(), &mut dispatch, &mut pending, &mut generation, &controller.shared, || clock.get());
    clock.set(now + START_LEAD);
    dispatch.as_mut().unwrap().sink.next_delay = Duration::from_micros(18_500);
    deliver(controller.idle.as_mut().unwrap(), &mut dispatch, &mut pending, &mut generation, &controller.shared, || clock.get());
    assert_eq!(clock.get(), now + Duration::from_micros(19_500));
    clock.set(now + Duration::from_millis(20));
    deliver(controller.idle.as_mut().unwrap(), &mut dispatch, &mut pending, &mut generation, &controller.shared, || clock.get());
    assert_eq!(controller.status().fault, Some(Fault::SenderStalled));
    assert!(!controller.status().armed);
    assert_eq!(record.lock().unwrap().messages, vec![vec![0xfa], vec![0xf8]]);
}

#[test]
fn midi_monitor_counts_backend_success_and_cleanup_but_excludes_failed_writes() {
    let meter = Arc::new(crate::midi::activity::Meter::default());
    let mut output = Dispatch::new(Monitored {
        sink: FakeSink { fail_attempt: Some(2), ..Default::default() },
        meter: meter.clone(),
    });
    let now = Instant::now();
    output.send(&packet(now, &[0x92, 60, 100]), || now).unwrap();
    assert!(output.send(&packet(now, &[0x92, 61, 100]), || now).is_err());
    output.cleanup(false).unwrap();
    assert_eq!(meter.failed_writes(), 1);
    assert_eq!(meter.recent().collect::<Vec<_>>(), [[0x82, 60, 0, 3], [0x92, 60, 100, 3]]);
}
