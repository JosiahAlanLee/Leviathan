// SPDX-License-Identifier: BSD-3-Clause
//! Experimental ByteBus USB-MIDI protocol. See docs/BYTEBUS_USB.md.
//! No device access, allocation or dependence on the host sample clock.
mod endpoint;
pub use endpoint::{Action, Endpoint};
mod receiver;
pub use receiver::{Capture, Event, Mode, Receiver};

pub const FRAME_LEN: usize = 16;
pub const MAX_ID: u32 = (1 << 21) - 1;
const PREFIX: [u8; 5] = [0xf0, 0x7d, b'B', b'B', 1];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Role {
    Low = 0,
    High = 1,
}

/// Never reuse a ticket, even after a missed edge or reconnect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ticket {
    pub epoch: u32,
    pub sequence: u32,
}

impl Ticket {
    pub fn valid(self) -> bool {
        (1..=MAX_ID).contains(&self.epoch) && self.sequence <= MAX_ID
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    Arm,
    Ready,
    Fire,
    Sample { nibble: u8, carry: bool, overflow: bool, sync_lost: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Packet {
    pub ticket: Ticket,
    pub role: Role,
    pub message: Message,
}

fn digits(n: u32) -> [u8; 3] {
    [n as u8 & 127, (n >> 7) as u8 & 127, (n >> 14) as u8 & 127]
}

fn number(bytes: &[u8]) -> u32 {
    u32::from(bytes[0]) | (u32::from(bytes[1]) << 7) | (u32::from(bytes[2]) << 14)
}

fn checksum(frame: &[u8]) -> u8 {
    frame[1..14].iter().fold(0u8, |sum, &b| sum.wrapping_sub(b)) & 127
}

impl Packet {
    pub fn encode(self) -> Option<[u8; FRAME_LEN]> {
        if !self.ticket.valid() { return None; }
        let (kind, data) = match self.message {
            Message::Arm => (1, 0),
            Message::Ready => (2, 0),
            Message::Fire if self.role == Role::Low => (3, 0),
            Message::Sample { nibble, carry, overflow, sync_lost } if nibble < 16 =>
                (4, nibble | (u8::from(carry) << 4) | (u8::from(overflow) << 5)
                    | (u8::from(sync_lost) << 6)),
            _ => return None,
        };
        let mut f = [0; FRAME_LEN];
        f[..5].copy_from_slice(&PREFIX);
        f[5] = kind;
        f[6] = self.role as u8;
        f[7..10].copy_from_slice(&digits(self.ticket.epoch));
        f[10..13].copy_from_slice(&digits(self.ticket.sequence));
        f[13] = data;
        f[14] = checksum(&f);
        f[15] = 0xf7;
        Some(f)
    }

    pub fn decode(f: &[u8]) -> Option<Self> {
        if f.len() != FRAME_LEN || !f.starts_with(&PREFIX) || f[15] != 0xf7
            || f[1..15].iter().any(|&b| b >= 128) || f[14] != checksum(f)
        {
            return None;
        }
        let role = match f[6] { 0 => Role::Low, 1 => Role::High, _ => return None };
        let ticket = Ticket { epoch: number(&f[7..10]), sequence: number(&f[10..13]) };
        if !ticket.valid() { return None; }
        let message = match (f[5], f[13]) {
            (1, 0) => Message::Arm,
            (2, 0) => Message::Ready,
            (3, 0) if role == Role::Low => Message::Fire,
            (4, v) => Message::Sample {
                nibble: v & 15, carry: v & 16 != 0, overflow: v & 32 != 0, sync_lost: v & 64 != 0,
            },
            _ => return None,
        };
        Some(Self { ticket, role, message })
    }
}

/// One stream per input port. Feed MIDI bytes after USB packet unpacking.
/// Dispatch real-time bytes to the transport separately, even inside SysEx.
#[derive(Default)]
pub struct Decoder {
    buf: [u8; FRAME_LEN],
    len: usize,
}

impl Decoder {
    pub fn push(&mut self, byte: u8) -> Option<Packet> {
        match byte {
            0xf8..=0xff => {}
            0xf0 => { self.buf[0] = byte; self.len = 1; }
            0xf7 if self.len == FRAME_LEN - 1 => {
                self.len = 0;
                self.buf[FRAME_LEN - 1] = byte;
                return Packet::decode(&self.buf);
            }
            0..=127 if self.len > 0 && self.len < FRAME_LEN - 1 => {
                self.buf[self.len] = byte;
                self.len += 1;
            }
            _ => self.len = 0,
        }
        None
    }
}

#[cfg(test)]
mod tests;
