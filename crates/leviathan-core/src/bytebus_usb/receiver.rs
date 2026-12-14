// SPDX-License-Identifier: BSD-3-Clause
use super::{Message, Packet, Role, Ticket, MAX_ID};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    LowOnly,
    Pair,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Capture {
    pub ticket: Ticket,
    pub word: u8,
    /// Bit zero is LOW carry, bit one is HIGH carry. Valid for this event only.
    pub carries: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Ignored,
    Pending,
    /// Send exactly once to the LOW clock owner.
    Fire(Packet),
    Published(Capture),
    /// Drop pending halves and require a fresh epoch.
    Fault,
}

#[derive(Clone, Copy)]
struct Pending {
    deadline: u64,
    ready: u8,
    received: u8,
    word: u8,
    carries: u8,
}

/// Single outstanding request. Time values use one monotonic host clock.
/// Device selection binds a port to a role independently of enumeration order.
#[derive(Default)]
pub struct Receiver {
    epoch: u32,
    next: u32,
    required: u8,
    pending: Option<Pending>,
    held: Option<u8>,
}

impl Receiver {
    pub fn start(&mut self, epoch: u32, mode: Mode) -> bool {
        if epoch <= self.epoch || epoch > MAX_ID { return false; }
        self.epoch = epoch;
        self.next = 0;
        self.required = match mode { Mode::LowOnly => 1, Mode::Pair => 3 };
        self.pending = None;
        self.held = None;
        true
    }

    pub fn disconnect(&mut self) {
        self.required = 0;
        self.pending = None;
        self.held = None;
    }

    pub fn held(&self) -> Option<u8> { self.held }

    fn ticket(&self) -> Ticket { Ticket { epoch: self.epoch, sequence: self.next } }

    pub fn arm(&mut self, now: u64, deadline: u64) -> Option<[Option<Packet>; 2]> {
        if self.required == 0 || self.next > MAX_ID || self.pending.is_some() || deadline <= now {
            return None;
        }
        self.pending = Some(Pending { deadline, ready: 0, received: 0, word: 0, carries: 0 });
        let arm = |role| Packet { ticket: self.ticket(), role, message: Message::Arm };
        Some([Some(arm(Role::Low)), (self.required == 3).then(|| arm(Role::High))])
    }

    fn fault(&mut self) -> Event {
        self.pending = None;
        self.required = 0;
        Event::Fault
    }

    /// Poll even when no packet arrives. A timeout never republishes a held word.
    pub fn poll(&mut self, now: u64) -> Event {
        if self.pending.is_some_and(|p| now >= p.deadline) {
            return self.fault();
        }
        Event::Ignored
    }

    pub fn receive(&mut self, port: Role, packet: Packet, now: u64) -> Event {
        if self.poll(now) == Event::Fault { return Event::Fault; }
        let ticket = self.ticket();
        let Some(p) = self.pending.as_mut() else { return Event::Ignored };
        let bit = 1 << (port as u8);
        if packet.ticket != ticket || self.required & bit == 0 { return Event::Ignored; }
        if packet.role != port { return self.fault(); }
        match packet.message {
            Message::Ready if p.ready & bit == 0 => {
                p.ready |= bit;
                if p.ready == self.required {
                    return Event::Fire(Packet { role: Role::Low, ticket, message: Message::Fire });
                }
                Event::Pending
            }
            Message::Sample { nibble, carry, overflow, sync_lost } => {
                if p.ready != self.required || overflow || sync_lost || nibble > 15 {
                    return self.fault();
                }
                let shift = 4 * (port as u8);
                if p.received & bit != 0 {
                    if (p.word >> shift) & 15 != nibble || (p.carries & bit != 0) != carry {
                        return self.fault();
                    }
                    return Event::Ignored;
                }
                p.received |= bit;
                p.word |= nibble << shift;
                if carry { p.carries |= bit; }
                if p.received != self.required { return Event::Pending; }
                let capture = Capture { ticket, word: p.word, carries: p.carries };
                self.held = Some(capture.word);
                self.pending = None;
                self.next += 1;
                Event::Published(capture)
            }
            _ => Event::Ignored,
        }
    }
}
