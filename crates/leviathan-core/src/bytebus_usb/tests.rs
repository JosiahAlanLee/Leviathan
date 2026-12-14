// SPDX-License-Identifier: BSD-3-Clause
use super::*;

fn wire(packet: Packet) -> Packet {
    let frame = packet.encode().unwrap();
    let mut decoder = Decoder::default();
    let mut output = None;
    for b in frame {
        assert!(decoder.push(0xf8).is_none());
        if let Some(p) = decoder.push(b) {
            assert!(output.replace(p).is_none());
        }
    }
    assert_eq!(output, Some(packet));
    output.unwrap()
}

fn sample(ticket: Ticket, role: Role, nibble: u8) -> Packet {
    Packet { ticket, role, message: Message::Sample {
        nibble, carry: false, overflow: false, sync_lost: false,
    }}
}

fn ready(host: &mut Receiver, modules: &mut [Endpoint; 2], now: u64) -> Ticket {
    let arms = host.arm(now, now + 10).unwrap();
    assert!(host.arm(now, now + 10).is_none());
    let mut fire = None;
    for arm in arms.into_iter().rev().flatten() {
        let m = &mut modules[arm.role as usize];
        let Action::Ready(r) = m.command(wire(arm)) else { panic!() };
        assert_eq!(m.command(arm), Action::Ignore);
        match host.receive(arm.role, wire(r), now) {
            Event::Pending => assert_eq!(arm.role, Role::High),
            Event::Fire(f) => assert!(fire.replace(f).is_none()),
            _ => panic!(),
        }
        assert_eq!(host.receive(arm.role, r, now), Event::Ignored);
    }
    let f = wire(fire.unwrap());
    assert_eq!(modules[0].command(f), Action::ScheduleStrobe);
    assert_eq!(modules[0].command(f), Action::Ignore);
    f.ticket
}

fn pins(n: u8) -> [bool; 4] { core::array::from_fn(|i| n & (1 << i) != 0) }
fn pair() -> [Endpoint; 2] { [Endpoint::new(Role::Low), Endpoint::new(Role::High)] }

#[test]
fn all_words_carries_reply_orders_and_repeated_publications() {
    let mut modules = pair();
    let mut host = Receiver::default();
    assert!(host.start(1, Mode::Pair));
    let mut sequence = 0;
    for word in 0..=255u8 {
        for carries in 0..4 {
            for reverse in [true, false] {
                let now = u64::from(sequence) * 10;
                let ticket = ready(&mut host, &mut modules, now);
                assert_eq!(ticket.sequence, sequence);
                let mut replies = [
                    wire(modules[0].strobe(pins(word), carries & 1 != 0).unwrap()),
                    wire(modules[1].strobe(pins(word >> 4), carries & 2 != 0).unwrap()),
                ];
                assert!(modules[0].strobe(pins(0), false).is_none());
                if reverse { replies.reverse(); }
                let [first, second] = replies;
                let held = host.held();
                assert_eq!(host.receive(first.role, first, now), Event::Pending);
                assert_eq!(host.receive(first.role, first, now), Event::Ignored);
                assert_eq!(host.held(), held);
                assert_eq!(host.receive(second.role, second, now), Event::Published(Capture {
                    ticket, word, carries,
                }));
                assert_eq!(host.receive(second.role, second, now), Event::Ignored);
                assert_eq!(host.held(), Some(word));
                sequence += 1;
            }
        }
    }
    assert_eq!(sequence, 2048);
}

#[test]
fn missed_edge_and_reconnect_never_pair_across_epochs() {
    let mut modules = pair();
    let mut host = Receiver::default();
    assert!(host.start(2, Mode::Pair));
    ready(&mut host, &mut modules, 0);
    for m in &mut modules {
        let p = m.strobe(pins(5), true).unwrap();
        host.receive(p.role, p, 1);
    }
    let t = ready(&mut host, &mut modules, 10);
    let low = modules[0].strobe(pins(0), false).unwrap();
    assert_eq!(host.receive(Role::Low, low, 11), Event::Pending);
    assert_eq!(host.poll(19), Event::Ignored);
    assert_eq!(host.poll(20), Event::Fault);
    assert_eq!(host.held(), Some(0x55));
    assert!(host.arm(21, 30).is_none());
    assert!(!host.start(2, Mode::Pair));
    assert!(host.start(3, Mode::Pair));
    let new = ready(&mut host, &mut modules, 30);
    assert_eq!(host.receive(Role::High, sample(t, Role::High, 15), 31), Event::Ignored);
    let high = modules[1].strobe(pins(9), false).unwrap();
    assert_eq!(host.receive(Role::High, high, 31), Event::Pending);
    host.disconnect();
    assert_eq!(host.held(), None);
    assert_eq!(host.receive(Role::Low, sample(new, Role::Low, 12), 32), Event::Ignored);
    assert!(!host.start(1, Mode::Pair));
    modules[1] = Endpoint::new(Role::High);
    assert!(host.start(4, Mode::Pair));
    ready(&mut host, &mut modules, 40);
    for m in &mut modules {
        let p = m.strobe(pins(7), false).unwrap();
        host.receive(p.role, p, 41);
    }
    assert_eq!(host.held(), Some(0x77));
}

#[test]
fn solo_low_rejects_strays_and_preserves_zero() {
    let mut host = Receiver::default();
    let mut modules = pair();
    assert!(host.start(42, Mode::LowOnly));
    for n in 0..16 {
        let now = u64::from(n) * 10;
        let ticket = ready(&mut host, &mut modules, now);
        assert_eq!(host.receive(Role::High, sample(ticket, Role::High, 8), now), Event::Ignored);
        let p = wire(modules[0].strobe(pins(n), false).unwrap());
        assert_eq!(host.receive(Role::Low, p, now), Event::Published(Capture { ticket, word: n, carries: 0 }));
    }
}

#[test]
fn malformed_frames_and_midi_stream_resynchronization() {
    let good = [0xf0, 0x7d, 0x42, 0x42, 1, 4, 0, 1, 0, 0, 42, 0, 0, 0x15, 0x3a, 0xf7];
    let packet = Packet::decode(&good).unwrap();
    assert_eq!(packet.encode(), Some(good));
    for i in 0..FRAME_LEN {
        assert_eq!(Packet::decode(&good[..i]), None);
        let mut bad = good;
        bad[i] ^= 1;
        assert_eq!(Packet::decode(&bad), None);
    }
    for (offset, value) in [(4, 2), (5, 5), (6, 2), (7, 0), (13, 0x80)] {
        let mut bad = good;
        bad[offset] = value;
        bad[14] = checksum(&bad);
        assert_eq!(Packet::decode(&bad), None);
    }
    let mut stream = Decoder::default();
    for b in good[..9].iter().copied().chain([0x90, 60, 64, 0xf7, 0xf0]).chain([0; 40])
        .chain([0xf7, 0xf0, 0x7d, 0x62, 0x01, 0xf7, 0xf0, 1])
    {
        assert!(stream.push(b).is_none());
    }
    assert_eq!(good.into_iter().find_map(|b| stream.push(b)), Some(packet));
}

#[test]
fn faults_never_publish_and_block_the_next_request() {
    for case in 0..6 {
        let mut host = Receiver::default();
        assert!(host.start(1, Mode::Pair));
        let t = ready(&mut host, &mut pair(), 0);
        let first = sample(t, Role::Low, 1);
        assert_eq!(host.receive(Role::Low, first, 1), Event::Pending);
        let packet = Packet {
            ticket: t, role: if case == 2 || case == 3 { Role::Low } else { Role::High },
            message: Message::Sample { nibble: if case == 5 { 16 } else { 2 }, carry: false,
                overflow: case == 0, sync_lost: case == 1 },
        };
        let port = if case == 3 { Role::Low } else { Role::High };
        assert_eq!(host.receive(port, packet, if case == 4 { 10 } else { 2 }), Event::Fault);
        assert_eq!(host.held(), None);
        assert!(host.arm(11, 20).is_none());
    }
}

#[test]
fn boundaries_and_early_sample() {
    let t = Ticket { epoch: MAX_ID, sequence: MAX_ID };
    wire(sample(t, Role::High, 15));
    assert!(sample(t, Role::Low, 16).encode().is_none());
    assert!(sample(Ticket { sequence: MAX_ID + 1, ..t }, Role::Low, 0).encode().is_none());
    let mut host = Receiver::default();
    assert!(!host.start(0, Mode::Pair));
    assert!(host.start(MAX_ID, Mode::Pair));
    assert!(host.arm(10, 10).is_none());
    let arm = host.arm(10, 11).unwrap()[0].unwrap();
    assert_eq!(host.receive(Role::Low, sample(arm.ticket, Role::Low, 3), 10), Event::Fault);
}

#[test]
fn reset_cancels_armed_modules_and_rejects_a_delayed_fire() {
    let mut host = Receiver::default();
    let mut modules = pair();
    assert!(host.start(1, Mode::Pair));
    let first = ready(&mut host, &mut modules, 0);
    for module in &mut modules {
        module.disarm();
        assert_eq!(module.strobe(pins(15), true), None);
    }
    assert!(host.start(2, Mode::Pair));
    let arm = host.arm(1, 4).unwrap()[0].unwrap();
    assert!(matches!(modules[0].command(arm), Action::Ready(_)));
    let late = Packet { role: Role::Low, ticket: first, message: Message::Fire };
    assert_eq!(modules[0].command(late), Action::Ignore);
    let early = modules[0].strobe(pins(3), false).unwrap();
    assert!(matches!(early.message, Message::Sample { sync_lost: true, .. }));
    assert_eq!(host.receive(Role::Low, early, 2), Event::Fault);
}
