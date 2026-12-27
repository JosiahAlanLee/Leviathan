// SPDX-License-Identifier: BSD-3-Clause
//! State-only ByteBus LAN UDP/UI adapter. Sans-I/O wire codecs and lease state
//! live in `leviathan_core::bytebus_lan`; no sockets on the audio thread.
use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher, Hasher},
    net::{SocketAddr, SocketAddrV4, UdpSocket},
    time::{Duration, Instant},
};

use eframe::egui;
use leviathan_core::bytebus_lan::{
    is_private_lan_ipv4, normalize_session, AudioTiming, ClientKind, Endpoint, MAX_VALUE,
    PERIOD_MICROS,
};

const PERIOD: Duration = Duration::from_micros(PERIOD_MICROS);

fn endpoint(s: &str) -> Result<SocketAddrV4, String> {
    let a = s
        .parse::<SocketAddrV4>()
        .map_err(|_| "Expected private IPv4:port".to_string())?;
    if a.port() == 0 || !is_private_lan_ipv4(a.ip().octets()) {
        return Err("Private IPv4 and nonzero port required".into());
    }
    Ok(a)
}

struct Link {
    socket: UdpSocket,
    peer: SocketAddrV4,
    start: Instant,
    endpoint: Endpoint,
}

impl Link {
    fn open(bind: SocketAddrV4, peer: SocketAddrV4, tx: u16, rx: u16) -> Result<Self, String> {
        if bind == peer || tx == 0 || rx == 0 {
            return Err("Distinct endpoints; nonzero streams required".into());
        }
        let session = normalize_session(RandomState::new().build_hasher().finish());
        let endpoint = Endpoint::new(ClientKind::Leviathan, tx, rx, session)
            .ok_or_else(|| "Distinct endpoints; nonzero streams required".to_string())?;
        let socket = UdpSocket::bind(bind).map_err(|e| e.to_string())?;
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        Ok(Self {
            socket,
            peer,
            start: Instant::now(),
            endpoint,
        })
    }

    fn elapsed_micros(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.start)
            .as_micros()
            .min(u128::from(MAX_VALUE)) as u64
    }

    fn disconnect(&mut self, now: Instant) {
        let now_us = self.elapsed_micros(now);
        if let Some(wire) = self.endpoint.encode_disconnect(now_us) {
            let _ = self.socket.send_to(&wire, self.peer);
        }
    }

    fn poll(&mut self, word: Option<u8>, publications: u64, now: Instant) -> Result<(), String> {
        let now_us = self.elapsed_micros(now);
        if let Some(wire) = self.endpoint.poll_state_tx(word, publications, now_us) {
            self.socket
                .send_to(&wire, self.peer)
                .map_err(|e| e.to_string())?;
        }
        let mut b = [0u8; 65];
        for _ in 0..64 {
            match self.socket.recv_from(&mut b) {
                Ok((n, src)) => {
                    if src == SocketAddr::V4(self.peer) {
                        let _ = self.endpoint.ingest(&b[..n], now_us);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }
}

pub struct Lan {
    bind: String,
    peer: String,
    tx: u16,
    rx: u16,
    receive: bool,
    open: bool,
    link: Option<Link>,
    status: String,
}

impl Default for Lan {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:9489".into(),
            peer: "127.0.0.1:9488".into(),
            tx: 1,
            rx: 3,
            receive: false,
            open: false,
            link: None,
            status: "Off".into(),
        }
    }
}

impl Lan {
    pub fn tick(&mut self, ctx: &egui::Context, word: Option<u8>, publications: u64) -> Option<u8> {
        let now = Instant::now();
        if let Some(link) = &mut self.link {
            ctx.request_repaint_after(PERIOD);
            if let Err(e) = link.poll(word, publications, now) {
                self.status = e;
                self.link = None;
                return None;
            }
            let now_us = link.elapsed_micros(now);
            let remote = link.endpoint.remote_word(now_us);
            if let Some(wire) =
                link.endpoint
                    .poll_health_tx(self.receive, AudioTiming::UNAVAILABLE, now_us)
            {
                // Best-effort management telemetry: a failed health send must not stop BBL1.
                let _ = link.socket.send_to(&wire, link.peer);
            }
            self.status = format!(
                "TX {} / RX {}",
                word.map_or_else(|| "—".into(), |w| format!("{w:02X}")),
                remote.map_or_else(|| "—".into(), |w| format!("{w:02X}"))
            );
            if self.receive {
                return remote;
            }
        }
        None
    }

    pub fn connected(&self) -> bool {
        self.link.is_some()
    }

    pub fn button(&mut self, ui: &mut egui::Ui) {
        if ui
            .selectable_label(self.link.is_some(), "ByteBus LAN")
            .clicked()
        {
            self.open = !self.open;
        }
    }

    pub fn show_window(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("ByteBus LAN v1")
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label("Trusted private LAN; held words, not remote clock.");
                ui.add_enabled_ui(self.link.is_none(), |ui| {
                    ui.label("Local bind IPv4:port");
                    ui.text_edit_singleline(&mut self.bind);
                    ui.label("Peer / relay IPv4:port");
                    ui.text_edit_singleline(&mut self.peer);
                    ui.horizontal(|ui| {
                        ui.label("TX stream");
                        ui.add(egui::DragValue::new(&mut self.tx).range(1..=65535));
                        ui.label("RX stream");
                        ui.add(egui::DragValue::new(&mut self.rx).range(1..=65535));
                    });
                });
                ui.checkbox(
                    &mut self.receive,
                    "Use remote word for live synthesis (local clock)",
                );
                if self.link.is_none() {
                    if ui.button("Start").clicked() {
                        match endpoint(&self.bind).and_then(|b| {
                            endpoint(&self.peer).and_then(|p| Link::open(b, p, self.tx, self.rx))
                        }) {
                            Ok(l) => {
                                self.link = Some(l);
                                self.status = "Listening".into();
                            }
                            Err(e) => self.status = e,
                        }
                    }
                } else if ui.button("Stop").clicked() {
                    if let Some(mut l) = self.link.take() {
                        l.disconnect(Instant::now());
                    }
                    self.status = "Off".into();
                }
                ui.label(&self.status);
            });
        self.open = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_core::bytebus_lan::{
        health_wire, Frame, HealthQuery, HealthReport, Receiver, LEASE_MICROS,
    };

    #[test]
    fn health_vector() {
        let b = health_wire(1, 3, 0x1234, 1, 2, 3, 4);
        assert_eq!(&b[..8], &[0x42, 0x42, 0x43, 0x31, 1, 3, 0x34, 0x12]);
        for (i, n) in [1u64, 2, 3, 4].into_iter().enumerate() {
            assert_eq!(&b[8 + i * 8..16 + i * 8], &n.to_le_bytes());
        }
        assert_eq!(&b[40..], &[0xff; 24]);
        assert!(Frame::decode(&b).is_none());
    }

    #[test]
    fn vector() {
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
    }

    #[test]
    fn lease_and_zero() {
        let mut r = Receiver::default();
        let f = Frame {
            word: Some(0),
            stream: 1,
            session: 1,
            seq: 1,
            publications: 0,
            micros: 0,
        };
        assert!(r.accept(f, 0));
        assert_eq!(r.word(0), Some(0));
        assert!(!r.accept(f, 700_000));
        assert_eq!(r.word(LEASE_MICROS), None);
        assert!(r.accept(Frame { session: 2, ..f }, LEASE_MICROS));
        assert!(!r.accept(Frame { seq: 2, ..f }, LEASE_MICROS * 2));
    }

    #[test]
    fn loopback() {
        let target = UdpSocket::bind("127.0.0.1:0").unwrap();
        target
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let peer = match target.local_addr().unwrap() {
            SocketAddr::V4(addr) => addr,
            SocketAddr::V6(_) => panic!("expected IPv4 loopback"),
        };
        let mut l = Link::open("127.0.0.1:0".parse().unwrap(), peer, 1, 2).unwrap();
        let local = l.socket.local_addr().unwrap();
        let now = Instant::now();
        l.poll(Some(0), 7, now).unwrap();

        let mut bytes = [0u8; 41];
        let (n, _) = target.recv_from(&mut bytes).unwrap();
        let f = Frame::decode(&bytes[..n]).unwrap();
        assert_eq!(f.word, Some(0));
        assert_eq!(f.publications, 7);

        target
            .send_to(
                &Frame {
                    word: Some(165),
                    stream: 2,
                    session: 1,
                    seq: 1,
                    publications: 0,
                    micros: 0,
                }
                .encode(),
                local,
            )
            .unwrap();
        target
            .send_to(
                &HealthQuery {
                    stream: 1,
                    session: f.session,
                }
                .encode(),
                local,
            )
            .unwrap();

        let mut got_word = false;
        for _ in 0..100 {
            let poll_now = Instant::now();
            l.poll(Some(0), 7, poll_now).unwrap();
            let now_us = l.elapsed_micros(poll_now);
            if l.endpoint.remote_word(now_us) == Some(165) {
                got_word = true;
                if let Some(health) =
                    l.endpoint
                        .poll_health_tx(true, AudioTiming::UNAVAILABLE, now_us)
                {
                    let rep = HealthReport::decode(&health).unwrap();
                    assert_eq!(rep.session, f.session);
                    assert_eq!(rep.received, 1);
                    assert!(rep.receive_selected);
                    assert!(rep.remote_valid);
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(got_word, "No loopback BBL1 response");
        panic!("No loopback BBQ1/BBC1 health response");
    }
}
