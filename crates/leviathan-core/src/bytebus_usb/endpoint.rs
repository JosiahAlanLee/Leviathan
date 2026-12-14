// SPDX-License-Identifier: BSD-3-Clause
//! Reference module state machine. The physical clock and pin drivers live outside it.
use super::{Message, Packet, Role, Ticket};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Ignore,
    Ready(Packet),
    ScheduleStrobe,
}

pub struct Endpoint {
    role: Role,
    last: Option<Ticket>,
    armed: bool,
    fired: bool,
}

impl Endpoint {
    pub fn new(role: Role) -> Self {
        Self { role, last: None, armed: false, fired: false }
    }

    /// Cancel any pending physical strobe at the same time as disarming.
    pub fn disarm(&mut self) {
        self.armed = false;
        self.fired = false;
    }

    pub fn command(&mut self, request: Packet) -> Action {
        let t = request.ticket;
        if request.role != self.role || !t.valid() { return Action::Ignore; }
        match request.message {
            Message::Arm => {
                let accept = match self.last {
                    None => t.sequence == 0,
                    Some(old) if t.epoch > old.epoch => t.sequence == 0,
                    Some(old) => !self.armed && t.epoch == old.epoch && t.sequence == old.sequence + 1,
                };
                if !accept { return Action::Ignore; }
                self.last = Some(t);
                self.armed = true;
                self.fired = false;
                Action::Ready(Packet { message: Message::Ready, ..request })
            }
            Message::Fire if self.role == Role::Low && self.armed && !self.fired && self.last == Some(t) => {
                self.fired = true;
                Action::ScheduleStrobe
            }
            _ => Action::Ignore,
        }
    }

    /// Latch the four input levels together on the shared physical edge.
    pub fn strobe(&mut self, inputs: [bool; 4], carry: bool) -> Option<Packet> {
        if !self.armed { return None; }
        let sync_lost = self.role == Role::Low && !self.fired;
        self.disarm();
        let mut nibble = 0;
        for (i, high) in inputs.into_iter().enumerate() {
            nibble |= u8::from(high) << i;
        }
        Some(Packet {
            ticket: self.last?,
            role: self.role,
            message: Message::Sample { nibble, carry, overflow: false, sync_lost },
        })
    }
}
