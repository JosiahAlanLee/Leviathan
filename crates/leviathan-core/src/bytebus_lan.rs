// SPDX-License-Identifier: BSD-3-Clause
//! Sans-I/O ByteBus LAN v1 state transport (`BBL1`), solicited health query
//! (`BBQ1`), management health reply (`BBC1`), and 750 ms receive-lease state
//! machine. See `docs/BYTEBUS_LAN.md`.
//!
//! No sockets, heap allocation, floating-point math, or dependence on the host
//! audio sample clock. Monotonic timestamps are expressed in microseconds
//! (`u64`) relative to a caller-owned epoch.
#![forbid(unsafe_code)]

pub const FRAME_LEN: usize = 40;
pub const QUERY_LEN: usize = 40;
pub const HEALTH_LEN: usize = 64;

pub const LEASE_MICROS: u64 = 750_000;
pub const PERIOD_MICROS: u64 = 40_000;
pub const HEALTH_PERIOD_MICROS: u64 = 1_000_000;

pub const MAX_VALUE: u64 = i64::MAX as u64;
pub const MAX_LOAD_P99_PERMILLE: u32 = 4_000;
pub const RETIRED_SESSIONS: usize = 64;

pub const FLAG_RECEIVE_SELECTED: u8 = 1 << 0;
pub const FLAG_REMOTE_VALID: u8 = 1 << 1;

const BBL1_MAGIC: [u8; 4] = *b"BBL1";
const BBQ1_MAGIC: [u8; 4] = *b"BBQ1";
const BBC1_MAGIC: [u8; 4] = *b"BBC1";
const VALID_FLAGS_MASK: u8 = FLAG_RECEIVE_SELECTED | FLAG_REMOTE_VALID;

/// Returns `true` when `ip` belongs to a permitted studio LAN range:
/// RFC 1918 private (`10/8`, `172.16/12`, `192.168/16`), IPv4 loopback
/// (`127/8`), or IPv4 link-local (`169.254/16`).
#[inline]
pub const fn is_private_lan_ipv4(ip: [u8; 4]) -> bool {
    ip[0] == 10
        || (ip[0] == 172 && (ip[1] & 0xf0) == 16)
        || (ip[0] == 192 && ip[1] == 168)
        || ip[0] == 127
        || (ip[0] == 169 && ip[1] == 254)
}

/// Clamps arbitrary 64-bit entropy into a valid nonzero ByteBus LAN session ID
/// (`1..=MAX_VALUE`).
#[inline]
pub const fn normalize_session(entropy: u64) -> u64 {
    let masked = entropy & MAX_VALUE;
    if masked == 0 {
        1
    } else {
        masked
    }
}

#[inline]
const fn read_u16_le(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

#[inline]
const fn read_u32_le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

#[inline]
const fn read_u64_le(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes([
        b[i],
        b[i + 1],
        b[i + 2],
        b[i + 3],
        b[i + 4],
        b[i + 5],
        b[i + 6],
        b[i + 7],
    ])
}

/// Canonical 40-byte `BBL1` musical state datagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub word: Option<u8>,
    pub stream: u16,
    pub session: u64,
    pub seq: u64,
    pub publications: u64,
    pub micros: u64,
}

impl Frame {
    #[inline]
    pub const fn valid(self) -> bool {
        self.stream != 0
            && self.session != 0
            && self.session <= MAX_VALUE
            && self.seq != 0
            && self.seq <= MAX_VALUE
            && self.publications <= MAX_VALUE
            && self.micros <= MAX_VALUE
    }

    pub fn encode(self) -> [u8; FRAME_LEN] {
        let mut b = [0u8; FRAME_LEN];
        b[..4].copy_from_slice(&BBL1_MAGIC);
        b[4] = u8::from(self.word.is_some());
        b[5] = self.word.unwrap_or(0);
        b[6..8].copy_from_slice(&self.stream.to_le_bytes());
        for (i, v) in [self.session, self.seq, self.publications, self.micros]
            .into_iter()
            .enumerate()
        {
            b[8 + i * 8..16 + i * 8].copy_from_slice(&v.to_le_bytes());
        }
        b
    }

    pub fn try_encode(self) -> Option<[u8; FRAME_LEN]> {
        if self.valid() {
            Some(self.encode())
        } else {
            None
        }
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != FRAME_LEN || b[..4] != BBL1_MAGIC || b[4] > 1 || (b[4] == 0 && b[5] != 0) {
            return None;
        }
        let f = Self {
            word: if b[4] == 1 { Some(b[5]) } else { None },
            stream: read_u16_le(b, 6),
            session: read_u64_le(b, 8),
            seq: read_u64_le(b, 16),
            publications: read_u64_le(b, 24),
            micros: read_u64_le(b, 32),
        };
        if f.valid() {
            Some(f)
        } else {
            None
        }
    }
}

/// Legacy-sized 40-byte `BBQ1` solicited health probe bound to an active
/// sender stream and session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HealthQuery {
    pub stream: u16,
    pub session: u64,
}

impl HealthQuery {
    #[inline]
    pub const fn valid(self) -> bool {
        self.stream != 0 && self.session != 0 && self.session <= MAX_VALUE
    }

    #[inline]
    pub const fn matches(self, tx_stream: u16, session: u64) -> bool {
        self.stream == tx_stream && self.session == session
    }

    pub fn encode(self) -> [u8; QUERY_LEN] {
        let mut b = [0u8; QUERY_LEN];
        b[..4].copy_from_slice(&BBQ1_MAGIC);
        b[6..8].copy_from_slice(&self.stream.to_le_bytes());
        b[8..16].copy_from_slice(&self.session.to_le_bytes());
        b
    }

    pub fn try_encode(self) -> Option<[u8; QUERY_LEN]> {
        if self.valid() {
            Some(self.encode())
        } else {
            None
        }
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != QUERY_LEN || b[..4] != BBQ1_MAGIC || b[4..6] != [0, 0] {
            return None;
        }
        let mut i = 16;
        while i < QUERY_LEN {
            if b[i] != 0 {
                return None;
            }
            i += 1;
        }
        let q = Self {
            stream: read_u16_le(b, 6),
            session: read_u64_le(b, 8),
        };
        if q.valid() {
            Some(q)
        } else {
            None
        }
    }
}

/// Client implementation identifier carried in byte 4 of `BBC1` packets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ClientKind {
    Leviathan = 1,
    Gorgon = 2,
    LeviathanDroid = 3,
}

impl ClientKind {
    #[inline]
    pub const fn from_wire(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Leviathan),
            2 => Some(Self::Gorgon),
            3 => Some(Self::LeviathanDroid),
            _ => None,
        }
    }
}

/// Optional real-time audio callback health counters in bytes `40..64` of
/// `BBC1`. Unpopulated fields serialize as all-ones (`u64::MAX` / `u32::MAX`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioTiming {
    pub callbacks: Option<u64>,
    pub deadline_misses: Option<u64>,
    pub xruns: Option<u32>,
    pub load_p99_permille: Option<u32>,
}

impl AudioTiming {
    pub const UNAVAILABLE: Self = Self {
        callbacks: None,
        deadline_misses: None,
        xruns: None,
        load_p99_permille: None,
    };

    #[inline]
    pub const fn valid(self) -> bool {
        let cb_ok = match self.callbacks {
            None => true,
            Some(v) => v <= MAX_VALUE,
        };
        let miss_ok = match self.deadline_misses {
            None => true,
            Some(v) => v <= MAX_VALUE,
        };
        let xrun_ok = match self.xruns {
            None => true,
            Some(v) => v < u32::MAX,
        };
        let load_ok = match self.load_p99_permille {
            None => true,
            Some(v) => v <= MAX_LOAD_P99_PERMILLE,
        };
        cb_ok && miss_ok && xrun_ok && load_ok
    }
}

/// Canonical 64-byte `BBC1` management telemetry datagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HealthReport {
    pub kind: ClientKind,
    pub receive_selected: bool,
    pub remote_valid: bool,
    pub stream: u16,
    pub session: u64,
    pub seq: u64,
    pub micros: u64,
    pub received: u64,
    pub timing: AudioTiming,
}

impl HealthReport {
    #[inline]
    pub const fn flags(self) -> u8 {
        let rx = if self.receive_selected {
            FLAG_RECEIVE_SELECTED
        } else {
            0
        };
        let remote = if self.remote_valid {
            FLAG_REMOTE_VALID
        } else {
            0
        };
        rx | remote
    }

    #[inline]
    pub const fn valid(self) -> bool {
        self.stream != 0
            && self.session != 0
            && self.session <= MAX_VALUE
            && self.seq != 0
            && self.seq <= MAX_VALUE
            && self.micros <= MAX_VALUE
            && self.received <= MAX_VALUE
            && self.timing.valid()
    }

    pub fn encode(self) -> [u8; HEALTH_LEN] {
        let mut b = health_wire(
            self.kind as u8,
            self.flags(),
            self.stream,
            self.session,
            self.seq,
            self.micros,
            self.received,
        );
        let callbacks = self.timing.callbacks.unwrap_or(u64::MAX);
        let misses = self.timing.deadline_misses.unwrap_or(u64::MAX);
        let xruns = self.timing.xruns.unwrap_or(u32::MAX);
        let load = self.timing.load_p99_permille.unwrap_or(u32::MAX);
        b[40..48].copy_from_slice(&callbacks.to_le_bytes());
        b[48..56].copy_from_slice(&misses.to_le_bytes());
        b[56..60].copy_from_slice(&xruns.to_le_bytes());
        b[60..64].copy_from_slice(&load.to_le_bytes());
        b
    }

    pub fn try_encode(self) -> Option<[u8; HEALTH_LEN]> {
        if self.valid() {
            Some(self.encode())
        } else {
            None
        }
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != HEALTH_LEN || b[..4] != BBC1_MAGIC || (b[5] & !VALID_FLAGS_MASK) != 0 {
            return None;
        }
        let kind = ClientKind::from_wire(b[4])?;
        let raw_cb = read_u64_le(b, 40);
        let raw_miss = read_u64_le(b, 48);
        let raw_xruns = read_u32_le(b, 56);
        let raw_load = read_u32_le(b, 60);

        let callbacks = if raw_cb == u64::MAX {
            None
        } else if raw_cb <= MAX_VALUE {
            Some(raw_cb)
        } else {
            return None;
        };
        let deadline_misses = if raw_miss == u64::MAX {
            None
        } else if raw_miss <= MAX_VALUE {
            Some(raw_miss)
        } else {
            return None;
        };
        let xruns = if raw_xruns == u32::MAX {
            None
        } else {
            Some(raw_xruns)
        };
        let load_p99_permille = if raw_load == u32::MAX {
            None
        } else if raw_load <= MAX_LOAD_P99_PERMILLE {
            Some(raw_load)
        } else {
            return None;
        };

        let report = Self {
            kind,
            receive_selected: (b[5] & FLAG_RECEIVE_SELECTED) != 0,
            remote_valid: (b[5] & FLAG_REMOTE_VALID) != 0,
            stream: read_u16_le(b, 6),
            session: read_u64_le(b, 8),
            seq: read_u64_le(b, 16),
            micros: read_u64_le(b, 24),
            received: read_u64_le(b, 32),
            timing: AudioTiming {
                callbacks,
                deadline_misses,
                xruns,
                load_p99_permille,
            },
        };
        if report.valid() {
            Some(report)
        } else {
            None
        }
    }
}

/// Encodes a 64-byte `BBC1` frame with unpopulated audio timing counters
/// (`[0xff; 24]` in bytes `40..64`).
pub fn health_wire(
    kind: u8,
    flags: u8,
    stream: u16,
    session: u64,
    seq: u64,
    micros: u64,
    received: u64,
) -> [u8; HEALTH_LEN] {
    let mut b = [0xff; HEALTH_LEN];
    b[..4].copy_from_slice(&BBC1_MAGIC);
    b[4] = kind;
    b[5] = flags;
    b[6..8].copy_from_slice(&stream.to_le_bytes());
    for (i, v) in [session, seq, micros, received].into_iter().enumerate() {
        b[8 + i * 8..16 + i * 8].copy_from_slice(&v.to_le_bytes());
    }
    b
}

/// Zero-allocation ByteBus LAN v1 state receiver enforcing monotonic sequence,
/// publication, and timestamp invariants, a 750 ms receive lease, and a fixed
/// 64-entry retired-session ring FIFO.
#[derive(Clone, Copy, Debug)]
pub struct Receiver {
    last: Option<(Frame, u64)>,
    retired: [u64; RETIRED_SESSIONS],
    retired_head: u8,
    retired_len: u8,
}

impl Default for Receiver {
    fn default() -> Self {
        Self::new()
    }
}

impl Receiver {
    pub const fn new() -> Self {
        Self {
            last: None,
            retired: [0; RETIRED_SESSIONS],
            retired_head: 0,
            retired_len: 0,
        }
    }

    pub const fn last_frame(&self) -> Option<(Frame, u64)> {
        self.last
    }

    pub fn lease_active(&self, now_us: u64) -> bool {
        match self.last {
            Some((_, at_us)) => now_us.saturating_sub(at_us) < LEASE_MICROS,
            None => false,
        }
    }

    pub fn is_retired(&self, session: u64) -> bool {
        let head = usize::from(self.retired_head);
        let len = usize::from(self.retired_len);
        let mut i = 0;
        while i < len {
            if self.retired[(head + i) & (RETIRED_SESSIONS - 1)] == session {
                return true;
            }
            i += 1;
        }
        false
    }

    fn retire(&mut self, session: u64) {
        let head = usize::from(self.retired_head);
        let len = usize::from(self.retired_len);
        if len < RETIRED_SESSIONS {
            self.retired[(head + len) & (RETIRED_SESSIONS - 1)] = session;
            self.retired_len += 1;
        } else {
            self.retired[head] = session;
            self.retired_head = ((head + 1) & (RETIRED_SESSIONS - 1)) as u8;
        }
    }

    /// Evaluates an inbound `Frame` (whose `stream` has already been matched by
    /// the caller or `Endpoint`) at monotonic timestamp `now_us`.
    pub fn accept(&mut self, f: Frame, now_us: u64) -> bool {
        if !f.valid() {
            return false;
        }
        if let Some((last, at_us)) = self.last {
            if last.session == f.session {
                if f.seq <= last.seq || f.publications < last.publications || f.micros < last.micros
                {
                    return false;
                }
            } else {
                if now_us.saturating_sub(at_us) < LEASE_MICROS || self.is_retired(f.session) {
                    return false;
                }
                self.retire(last.session);
            }
        }
        self.last = Some((f, now_us));
        true
    }

    /// Returns the currently held remote word if accepted within the last
    /// `LEASE_MICROS` (`750_000` us) and not cleared by a disconnected frame.
    pub fn word(&self, now_us: u64) -> Option<u8> {
        match self.last {
            Some((f, at_us)) if now_us.saturating_sub(at_us) < LEASE_MICROS => f.word,
            _ => None,
        }
    }
}

/// Outcome of feeding a peer UDP payload into [`Endpoint::ingest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ingest {
    Ignored,
    HealthRequested,
    StateAccepted(Frame),
}

/// Sans-I/O ByteBus LAN v1 endpoint combining 25 Hz (`40 ms`) `BBL1` transmit
/// pacing, subscribed-stream `Receiver` lease tracking, `BBQ1` probe matching,
/// and 1 Hz (`1 s`) rate-limited `BBC1` health replies.
#[derive(Clone, Copy, Debug)]
pub struct Endpoint {
    kind: ClientKind,
    tx: u16,
    rx: u16,
    session: u64,
    seq: u64,
    publications: u64,
    sent_us: Option<u64>,
    receiver: Receiver,
    health_sent_us: Option<u64>,
    health_seq: u64,
    received: u64,
    health_requested: bool,
}

impl Endpoint {
    pub const fn new(kind: ClientKind, tx: u16, rx: u16, session: u64) -> Option<Self> {
        if tx == 0 || rx == 0 || session == 0 || session > MAX_VALUE {
            return None;
        }
        Some(Self {
            kind,
            tx,
            rx,
            session,
            seq: 0,
            publications: 0,
            sent_us: None,
            receiver: Receiver::new(),
            health_sent_us: None,
            health_seq: 0,
            received: 0,
            health_requested: false,
        })
    }

    #[inline]
    pub const fn tx_stream(&self) -> u16 {
        self.tx
    }

    #[inline]
    pub const fn rx_stream(&self) -> u16 {
        self.rx
    }

    #[inline]
    pub const fn session(&self) -> u64 {
        self.session
    }

    #[inline]
    pub const fn received(&self) -> u64 {
        self.received
    }

    #[inline]
    pub const fn receiver(&self) -> &Receiver {
        &self.receiver
    }

    #[inline]
    pub fn should_send_state(&self, now_us: u64) -> bool {
        match self.sent_us {
            None => true,
            Some(at_us) => now_us.saturating_sub(at_us) >= PERIOD_MICROS,
        }
    }

    /// Advances the local `BBL1` sequence counter immediately and returns the
    /// encoded 40-byte wire frame.
    pub fn send_state_now(
        &mut self,
        word: Option<u8>,
        publications: u64,
        now_us: u64,
    ) -> Option<[u8; FRAME_LEN]> {
        let clamped_pubs = publications.min(MAX_VALUE);
        if clamped_pubs > self.publications {
            self.publications = clamped_pubs;
        }
        if self.seq >= MAX_VALUE {
            return None;
        }
        self.seq += 1;
        let frame = Frame {
            word,
            stream: self.tx,
            session: self.session,
            seq: self.seq,
            publications: self.publications,
            micros: now_us.min(MAX_VALUE),
        };
        let wire = frame.try_encode()?;
        self.sent_us = Some(now_us);
        Some(wire)
    }

    /// Updates monotonic publication count and emits a `BBL1` frame when the
    /// 40 ms (`PERIOD_MICROS`) transmit interval has elapsed.
    pub fn poll_state_tx(
        &mut self,
        word: Option<u8>,
        publications: u64,
        now_us: u64,
    ) -> Option<[u8; FRAME_LEN]> {
        let clamped_pubs = publications.min(MAX_VALUE);
        if clamped_pubs > self.publications {
            self.publications = clamped_pubs;
        }
        if self.should_send_state(now_us) {
            self.send_state_now(word, self.publications, now_us)
        } else {
            None
        }
    }

    /// Encodes an immediate `BBL1` disconnect frame (`word = None`) retaining
    /// the highest observed local publication counter.
    pub fn encode_disconnect(&mut self, now_us: u64) -> Option<[u8; FRAME_LEN]> {
        self.send_state_now(None, self.publications, now_us)
    }

    /// Processes a UDP payload already verified to originate from the
    /// configured peer IPv4 address and port.
    pub fn ingest(&mut self, datagram: &[u8], now_us: u64) -> Ingest {
        if let Some(query) = HealthQuery::decode(datagram) {
            if query.matches(self.tx, self.session) {
                self.health_requested = true;
                return Ingest::HealthRequested;
            }
            return Ingest::Ignored;
        }
        if let Some(frame) = Frame::decode(datagram) {
            if frame.stream == self.rx && self.receiver.accept(frame, now_us) {
                self.received = self.received.saturating_add(1).min(MAX_VALUE);
                return Ingest::StateAccepted(frame);
            }
        }
        Ingest::Ignored
    }

    #[inline]
    pub fn remote_word(&self, now_us: u64) -> Option<u8> {
        self.receiver.word(now_us)
    }

    /// Emits a solicited 64-byte `BBC1` health report at most once per
    /// `HEALTH_PERIOD_MICROS` (`1_000_000` us).
    pub fn poll_health_tx(
        &mut self,
        receive_selected: bool,
        timing: AudioTiming,
        now_us: u64,
    ) -> Option<[u8; HEALTH_LEN]> {
        let due = match self.health_sent_us {
            None => true,
            Some(at_us) => now_us.saturating_sub(at_us) >= HEALTH_PERIOD_MICROS,
        };
        if !self.health_requested || !due || self.health_seq >= MAX_VALUE {
            return None;
        }
        self.health_requested = false;
        self.health_sent_us = Some(now_us);
        self.health_seq += 1;
        let report = HealthReport {
            kind: self.kind,
            receive_selected,
            remote_valid: self.remote_word(now_us).is_some(),
            stream: self.tx,
            session: self.session,
            seq: self.health_seq,
            micros: now_us.min(MAX_VALUE),
            received: self.received,
            timing,
        };
        report.try_encode()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bbl1_golden_vector_and_validation() {
        let f = Frame {
            word: Some(0),
            stream: 0x1234,
            session: 1,
            seq: 2,
            publications: 3,
            micros: 4,
        };
        let expected = [
            0x42, 0x42, 0x4c, 0x31, 1, 0, 0x34, 0x12, 1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0,
            0, 3, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(f.encode(), expected);
        assert_eq!(Frame::decode(&expected), Some(f));
        assert_eq!(Frame::decode(&expected[..39]), None);

        // Disconnected packet with nonzero word byte must be rejected.
        let mut bad_disc = expected;
        bad_disc[4] = 0;
        bad_disc[5] = 1;
        assert_eq!(Frame::decode(&bad_disc), None);

        // Flag > 1 must be rejected.
        let mut bad_flag = expected;
        bad_flag[4] = 2;
        assert_eq!(Frame::decode(&bad_flag), None);

        // Zero stream, session, or seq and > 2^63 - 1 fields must be rejected.
        assert_eq!(Frame { stream: 0, ..f }.try_encode(), None);
        assert_eq!(Frame { session: 0, ..f }.try_encode(), None);
        assert_eq!(Frame { seq: 0, ..f }.try_encode(), None);
        assert_eq!(
            Frame::decode(
                &Frame {
                    micros: MAX_VALUE + 1,
                    ..f
                }
                .encode()
            ),
            None
        );
    }

    #[test]
    fn bbq1_strict_query_codec() {
        let q = HealthQuery {
            stream: 7,
            session: 0x0102_0304_0506_0708,
        };
        let wire = q.try_encode().unwrap();
        assert_eq!(&wire[..8], &[0x42, 0x42, 0x51, 0x31, 0, 0, 7, 0]);
        assert_eq!(HealthQuery::decode(&wire), Some(q));
        assert!(q.matches(7, 0x0102_0304_0506_0708));
        assert!(!q.matches(8, 0x0102_0304_0506_0708));
        assert_eq!(Frame::decode(&wire), None);

        // Nonzero reserved bytes in 4..6 or 16..40 must be rejected.
        let mut dirty_hdr = wire;
        dirty_hdr[4] = 1;
        assert_eq!(HealthQuery::decode(&dirty_hdr), None);

        let mut dirty_tail = wire;
        dirty_tail[39] = 1;
        assert_eq!(HealthQuery::decode(&dirty_tail), None);
    }

    #[test]
    fn bbc1_health_vector_and_timing_roundtrip() {
        let b = health_wire(1, 3, 0x1234, 1, 2, 3, 4);
        assert_eq!(&b[..8], &[0x42, 0x42, 0x43, 0x31, 1, 3, 0x34, 0x12]);
        for (i, n) in [1u64, 2, 3, 4].into_iter().enumerate() {
            assert_eq!(&b[8 + i * 8..16 + i * 8], &n.to_le_bytes());
        }
        assert_eq!(&b[40..], &[0xff; 24]);
        assert_eq!(Frame::decode(&b), None);

        let parsed = HealthReport::decode(&b).unwrap();
        assert_eq!(parsed.kind, ClientKind::Leviathan);
        assert!(parsed.receive_selected);
        assert!(parsed.remote_valid);
        assert_eq!(parsed.timing, AudioTiming::UNAVAILABLE);
        assert_eq!(parsed.encode(), b);

        let timed = HealthReport {
            kind: ClientKind::LeviathanDroid,
            receive_selected: true,
            remote_valid: false,
            stream: 3,
            session: 11,
            seq: 5,
            micros: 2_000_000,
            received: 42,
            timing: AudioTiming {
                callbacks: Some(123),
                deadline_misses: Some(2),
                xruns: Some(1),
                load_p99_permille: Some(900),
            },
        };
        let timed_wire = timed.try_encode().unwrap();
        assert_eq!(HealthReport::decode(&timed_wire), Some(timed));

        // Load > 4000 permille (400.0%) and unknown flag bits must be rejected.
        let mut bad_load = timed_wire;
        bad_load[60..64].copy_from_slice(&4_001u32.to_le_bytes());
        assert_eq!(HealthReport::decode(&bad_load), None);

        let mut bad_flags = timed_wire;
        bad_flags[5] = 0x80;
        assert_eq!(HealthReport::decode(&bad_flags), None);
    }

    #[test]
    fn lease_valid_zero_disconnect_and_monotonic_high_water() {
        let mut r = Receiver::new();
        let f = Frame {
            word: Some(0),
            stream: 1,
            session: 1,
            seq: 1,
            publications: 5,
            micros: 100,
        };
        assert!(r.accept(f, 0));
        assert!(r.lease_active(0));
        assert_eq!(r.word(0), Some(0));

        // Duplicate sequence cannot renew the lease.
        assert!(!r.accept(f, 700_000));
        assert_eq!(r.word(749_999), Some(0));
        assert_eq!(r.word(LEASE_MICROS), None);
        assert!(!r.lease_active(LEASE_MICROS));

        // Backwards publications or micros on same session must be rejected even after timeout.
        assert!(!r.accept(
            Frame {
                seq: 2,
                publications: 4,
                ..f
            },
            LEASE_MICROS + 10
        ));
        assert!(!r.accept(
            Frame {
                seq: 2,
                micros: 99,
                ..f
            },
            LEASE_MICROS + 10
        ));

        // Valid disconnected packet clears word immediately while keeping active lease.
        assert!(r.accept(
            Frame {
                word: None,
                seq: 2,
                publications: 6,
                micros: 200,
                ..f
            },
            800_000
        ));
        assert!(r.lease_active(800_000));
        assert_eq!(r.word(800_000), None);
        assert_eq!(r.last_frame().unwrap().0.seq, 2);
    }

    #[test]
    fn retired_session_fifo_evicts_oldest_after_64_switches() {
        let mut r = Receiver::new();
        let mut now = 0u64;

        // Sessions 1..=65: retiring sessions 1..=64 fills the 64-entry ring.
        for session in 1..=65u64 {
            let f = Frame {
                word: Some((session & 0xff) as u8),
                stream: 1,
                session,
                seq: 1,
                publications: 0,
                micros: 0,
            };
            assert!(r.accept(f, now));
            now += LEASE_MICROS;
        }
        for retired_id in 1..=64u64 {
            assert!(r.is_retired(retired_id));
            assert!(!r.accept(
                Frame {
                    word: Some(1),
                    stream: 1,
                    session: retired_id,
                    seq: 2,
                    publications: 0,
                    micros: 0,
                },
                now
            ));
        }

        // Switching to session 66 retires 65 and evicts oldest session 1.
        assert!(r.accept(
            Frame {
                word: Some(0x42),
                stream: 1,
                session: 66,
                seq: 1,
                publications: 0,
                micros: 0,
            },
            now
        ));
        assert!(!r.is_retired(1));
        assert!(r.is_retired(2));
        assert!(r.is_retired(65));

        now += LEASE_MICROS;
        assert!(r.accept(
            Frame {
                word: Some(0x99),
                stream: 1,
                session: 1,
                seq: 1,
                publications: 0,
                micros: 0,
            },
            now
        ));
    }

    #[test]
    fn sans_io_endpoint_tx_pacing_rx_filtering_and_health_rate_limit() {
        assert!(Endpoint::new(ClientKind::Leviathan, 0, 1, 1).is_none());
        assert!(Endpoint::new(ClientKind::Leviathan, 1, 0, 1).is_none());
        assert!(Endpoint::new(ClientKind::Leviathan, 1, 2, 0).is_none());

        let session = normalize_session(0);
        assert_eq!(session, 1);
        let mut ep = Endpoint::new(ClientKind::Leviathan, 1, 3, 99).unwrap();
        assert_eq!(ep.tx_stream(), 1);
        assert_eq!(ep.rx_stream(), 3);
        assert_eq!(ep.session(), 99);

        // First poll transmits immediately; next poll before 40 ms is suppressed.
        let tx0 = ep.poll_state_tx(Some(0xa5), 7, 0).unwrap();
        let decoded0 = Frame::decode(&tx0).unwrap();
        assert_eq!(decoded0.word, Some(0xa5));
        assert_eq!(decoded0.seq, 1);
        assert_eq!(decoded0.publications, 7);
        assert!(ep.poll_state_tx(Some(0xa5), 5, 39_999).is_none());

        // Monotonic publications floor holds 7 even when caller passes 5.
        let tx1 = ep.poll_state_tx(Some(0x5a), 5, PERIOD_MICROS).unwrap();
        assert_eq!(Frame::decode(&tx1).unwrap().publications, 7);
        assert_eq!(Frame::decode(&tx1).unwrap().seq, 2);

        // Wrong stream is ignored; subscribed stream 3 is accepted.
        let wrong = Frame {
            word: Some(12),
            stream: 2,
            session: 500,
            seq: 1,
            publications: 0,
            micros: 0,
        }
        .encode();
        assert_eq!(ep.ingest(&wrong, PERIOD_MICROS), Ingest::Ignored);
        assert_eq!(ep.received(), 0);

        let right_frame = Frame {
            word: Some(0x7f),
            stream: 3,
            session: 500,
            seq: 1,
            publications: 0,
            micros: 100,
        };
        assert_eq!(
            ep.ingest(&right_frame.encode(), PERIOD_MICROS),
            Ingest::StateAccepted(right_frame)
        );
        assert_eq!(ep.received(), 1);
        assert_eq!(ep.remote_word(PERIOD_MICROS), Some(0x7f));
        assert_eq!(ep.receiver().last_frame().unwrap().0, right_frame);

        // BBQ1 probe with wrong session is ignored; matching probe queues 1 Hz BBC1 reply.
        let bad_probe = HealthQuery {
            stream: 1,
            session: 98,
        }
        .encode();
        assert_eq!(ep.ingest(&bad_probe, 50_000), Ingest::Ignored);
        assert!(ep
            .poll_health_tx(true, AudioTiming::UNAVAILABLE, 50_000)
            .is_none());

        let ok_probe = HealthQuery {
            stream: 1,
            session: 99,
        }
        .encode();
        assert_eq!(ep.ingest(&ok_probe, 50_000), Ingest::HealthRequested);
        let h1 = ep
            .poll_health_tx(true, AudioTiming::UNAVAILABLE, 50_000)
            .unwrap();
        let rep1 = HealthReport::decode(&h1).unwrap();
        assert_eq!(rep1.seq, 1);
        assert_eq!(rep1.received, 1);
        assert!(rep1.receive_selected);
        assert!(rep1.remote_valid);

        // Re-probing within 1 s waits until HEALTH_PERIOD_MICROS elapses.
        assert_eq!(ep.ingest(&ok_probe, 100_000), Ingest::HealthRequested);
        assert!(ep
            .poll_health_tx(true, AudioTiming::UNAVAILABLE, 1_049_999)
            .is_none());
        let h2 = ep
            .poll_health_tx(
                true,
                AudioTiming::UNAVAILABLE,
                50_000 + HEALTH_PERIOD_MICROS,
            )
            .unwrap();
        let rep2 = HealthReport::decode(&h2).unwrap();
        assert_eq!(rep2.seq, 2);
        // Remote BBL1 lease expired at 40_000 + 750_000 = 790_000 us.
        assert!(!rep2.remote_valid);

        // Disconnect frame clears word and advances sequence.
        let disc = ep.encode_disconnect(1_100_000).unwrap();
        let disc_frame = Frame::decode(&disc).unwrap();
        assert_eq!(disc_frame.word, None);
        assert_eq!(disc_frame.seq, 3);
        assert_eq!(disc_frame.publications, 7);
    }

    #[test]
    fn private_lan_ipv4_filter_matches_spec_ranges() {
        assert!(is_private_lan_ipv4([127, 0, 0, 1]));
        assert!(is_private_lan_ipv4([10, 42, 0, 9]));
        assert!(is_private_lan_ipv4([172, 16, 0, 1]));
        assert!(is_private_lan_ipv4([172, 31, 255, 254]));
        assert!(is_private_lan_ipv4([192, 168, 1, 10]));
        assert!(is_private_lan_ipv4([169, 254, 10, 20]));

        assert!(!is_private_lan_ipv4([172, 15, 255, 255]));
        assert!(!is_private_lan_ipv4([172, 32, 0, 1]));
        assert!(!is_private_lan_ipv4([8, 8, 8, 8]));
        assert!(!is_private_lan_ipv4([1, 1, 1, 1]));
        assert!(!is_private_lan_ipv4([224, 0, 0, 1]));
    }
}
