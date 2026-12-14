// SPDX-License-Identifier: BSD-3-Clause
//! Virtual USB ports only. Example: cargo run -p leviathan-core --example bytebus_usb -- 00 A5 A5 FF
use leviathan_core::bytebus_usb::{Action, Decoder, Endpoint, Event, Mode, Packet, Receiver, Role};

fn wire(packet: Packet, trace: bool) -> Packet {
    let frame = packet.encode().expect("valid outgoing packet");
    if trace { println!("{frame:02X?}  {:?} {:?}", packet.role, packet.message); }
    let mut decoder = Decoder::default();
    frame.into_iter().find_map(|b| decoder.push(b)).expect("complete packet")
}

fn main() -> Result<(), String> {
    let mut words = Vec::new();
    let mut mode = Mode::Pair;
    let mut trace = false;
    let mut drop_high = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--low" => mode = Mode::LowOnly,
            "--trace" => trace = true,
            "--miss" => drop_high = true,
            "--help" => {
                println!("bytebus_usb [--low] [--trace] [--miss] [hex words ...]");
                return Ok(());
            }
            _ => words.push(u8::from_str_radix(arg.trim_start_matches("0x"), 16)
                .map_err(|_| format!("expected a hexadecimal byte, got {arg}"))?),
        }
    }
    if drop_high && mode == Mode::LowOnly { return Err("--miss needs two modules".into()); }
    if words.is_empty() {
        words.extend(if mode == Mode::Pair { [0x00, 0xa5, 0xa5, 0xff] } else { [0, 5, 5, 15] });
    }
    if drop_high && words.len() < 2 { return Err("--miss drops the second capture".into()); }
    if mode == Mode::LowOnly && words.iter().any(|&x| x > 15) {
        return Err("--low accepts 0 through F".into());
    }
    let mut host = Receiver::default();
    let mut low = Endpoint::new(Role::Low);
    let mut high = Endpoint::new(Role::High);
    let mut epoch = 1;
    assert!(host.start(epoch, mode));
    for (i, word) in words.into_iter().enumerate() {
        let now = i as u64 * 100;
        let deadline = now + 80;
        let arms = host.arm(now, deadline).ok_or("cannot arm")?;
        // The HIGH device is enumerated first.
        for arm in arms.into_iter().rev().flatten() {
            let module = if arm.role == Role::Low { &mut low } else { &mut high };
            let Action::Ready(ready) = module.command(wire(arm, trace)) else { return Err("not ready".into()) };
            match host.receive(arm.role, wire(ready, trace), now + 1) {
                Event::Fire(packet) => assert_eq!(low.command(wire(packet, trace)), Action::ScheduleStrobe),
                Event::Pending => {}
                other => return Err(format!("unexpected {other:?}")),
            }
        }
        let pins = |value: u8| core::array::from_fn(|bit| value & (1 << bit) != 0);
        let mut result = host.receive(Role::Low, wire(low.strobe(pins(word), false).unwrap(), trace), now + 2);
        if drop_high && i == 1 {
            assert_eq!(host.poll(deadline), Event::Fault);
            println!("missed HIGH edge · holding {:02X?} · no publication", host.held());
            epoch += 1;
            assert!(host.start(epoch, mode));
            continue;
        }
        if mode == Mode::Pair {
            let reply = high.strobe(pins(word >> 4), false).unwrap();
            result = host.receive(Role::High, wire(reply, trace), now + 3);
        }
        let Event::Published(capture) = result else { return Err("incomplete capture".into()) };
        assert_eq!(capture.word, word);
        println!("{} / {}  {:02X}  {:08b}", capture.ticket.epoch, capture.ticket.sequence, word, word);
    }
    Ok(())
}
