use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::Instant;

use eframe::egui;
use leviathan_core::{
    CvFrame, SoundLane, SoundLinkPacket, LEGACY_NUM_LANES, LEGACY_SOUND_LINK_BYTES, NUM_LANES,
    SOUND_LINK_MAGIC, SOUND_LINK_VERSION,
    SOUND_PARAMS,
};

const PACKET_BYTES: usize = core::mem::size_of::<SoundLinkPacket>();
const DEFAULT_PORT: u16 = 9477;

const _: () = assert!(PACKET_BYTES == 432);

fn build_packet(cv: &CvFrame, playing: bool, sequence: u64, timestamp_ns: u64) -> SoundLinkPacket {
    let mut lanes = [SoundLane::default(); NUM_LANES];
    for (i, lane) in lanes.iter_mut().enumerate() {
        *lane = SoundLane {
            sound: cv.locks[i],
            gate: cv.gate_v[i],
            velocity: cv.velocity_v[i],
            pitch: cv.pitch_v[i],
        };
    }
    SoundLinkPacket {
        magic: SOUND_LINK_MAGIC,
        version: SOUND_LINK_VERSION,
        bytes: PACKET_BYTES as u32,
        sequence,
        timestamp_ns,
        playing: u8::from(playing),
        pad: [0; 7],
        beat: cv.beat,
        lanes,
    }
}

fn encode_packet(pkt: &SoundLinkPacket) -> [u8; PACKET_BYTES] {
    let mut buf = [0u8; PACKET_BYTES];
    buf[0..8].copy_from_slice(&pkt.magic.to_le_bytes());
    buf[8..12].copy_from_slice(&pkt.version.to_le_bytes());
    buf[12..16].copy_from_slice(&pkt.bytes.to_le_bytes());
    buf[16..24].copy_from_slice(&pkt.sequence.to_le_bytes());
    buf[24..32].copy_from_slice(&pkt.timestamp_ns.to_le_bytes());
    buf[32] = pkt.playing;
    buf[33..40].copy_from_slice(&pkt.pad);
    buf[40..48].copy_from_slice(&pkt.beat.to_le_bytes());

    for (idx, lane) in pkt.lanes.iter().enumerate() {
        let base = 48 + idx * 48;
        buf[base..base + 2].copy_from_slice(&lane.sound.machine.to_le_bytes());
        buf[base + 2..base + 4].copy_from_slice(&lane.sound.mask.to_le_bytes());
        for slot in 0..SOUND_PARAMS {
            let off = base + 4 + slot * 4;
            buf[off..off + 4].copy_from_slice(&lane.sound.values[slot].to_le_bytes());
        }
        buf[base + 36..base + 40].copy_from_slice(&lane.gate.to_le_bytes());
        buf[base + 40..base + 44].copy_from_slice(&lane.velocity.to_le_bytes());
        buf[base + 44..base + 48].copy_from_slice(&lane.pitch.to_le_bytes());
    }
    buf
}

fn encode_legacy_v2(mut packet: SoundLinkPacket) -> [u8; LEGACY_SOUND_LINK_BYTES] {
    packet.version = 2;
    packet.bytes = LEGACY_SOUND_LINK_BYTES as u32;
    encode_packet(&packet)[..LEGACY_SOUND_LINK_BYTES].try_into().unwrap()
}

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
enum WireMode {
    #[default]
    NativeV3,
    LegacyV2,
    SnapshotV1,
}

impl WireMode {
    const ALL: [Self; 3] = [Self::NativeV3, Self::LegacyV2, Self::SnapshotV1];

    fn label(self) -> &'static str {
        match self {
            Self::NativeV3 => "Native UDP v3 (8 lanes)",
            Self::LegacyV2 => "Legacy UDP v2 (6 lanes)",
            Self::SnapshotV1 => "GORGLNK2 v1 (6 lanes)",
        }
    }
}

// Gorgon spec/soundlink-udp-v1.md. The app constructs both its live and
// offline evaluators with EngineConfig::default() CV conventions.
// Explicit arguments allow callers with alternate CV origins to convert
// correctly rather than infer units from sample magnitude.
fn encode_snapshot_v1(cv:&CvFrame,playing:bool,sequence:u64,timestamp_ns:u64,
    pitch_zero:i32,v_high:f32)->Result<[u8; LEGACY_SOUND_LINK_BYTES], &'static str>{
    if !cv.beat.is_finite()||cv.beat<0.0||!(v_high==5.0||v_high==10.0){
        return Err("invalid snapshot transport or CV scale");
    }
    let mut pkt=build_packet(cv,playing,sequence,timestamp_ns);
    for lane in &mut pkt.lanes[..LEGACY_NUM_LANES] {
        if !(-1..=191).contains(&lane.sound.machine)||lane.sound.mask>255 {
            return Err("invalid snapshot machine or mask");
        }
        for slot in 0..SOUND_PARAMS {
            let value=&mut lane.sound.values[slot];
            if lane.sound.mask&(1<<slot)==0{*value=0.0;}
            else if !(0.0..=1.0).contains(value){return Err("invalid snapshot normalized control");}
        }
        if !(lane.gate==0.0||lane.gate==v_high)||!(0.0..=v_high).contains(&lane.velocity)||!lane.pitch.is_finite(){
            return Err("invalid snapshot CV");
        }
        // Preserve signed zero where no scaling/origin change is needed.
        if v_high!=10.0 {
            lane.gate*=10.0/v_high;
            lane.velocity*=10.0/v_high;
        }
        if pitch_zero!=60 {lane.pitch+=(f64::from(pitch_zero)-60.0) as f32/12.0;}
        if !lane.pitch.is_finite(){return Err("invalid converted pitch");}
    }
    let mut wire = encode_legacy_v2(pkt);
    wire[..8].copy_from_slice(b"GORGLNK2");
    wire[8..12].copy_from_slice(&1u32.to_le_bytes());
    Ok(wire)
}

// A native peer may acknowledge a frame by returning the exact bytes.
// Never emit in response to a reply or apply incoming data to the engine.
const HISTORY: usize = 256;

#[derive(Default)]
struct ReturnMonitor {
    pending: Vec<Option<[u8; PACKET_BYTES]>>,
    count: u64,
    last: Option<u64>,
    trace: bool,
}

impl ReturnMonitor {
    fn sent(&mut self, sequence: u64, frame: &[u8]) {
        if self.pending.is_empty() {
            self.pending.resize(HISTORY, None);
        }
        self.pending[sequence as usize % HISTORY] = frame.try_into().ok();
    }

    fn poll(&mut self, socket: &UdpSocket, target: SocketAddr) {
        // Keep work bounded on the UI thread. An extra byte detects truncation.
        let mut buf = [0; PACKET_BYTES + 1];
        for _ in 0..32 {
            let Ok((n, peer)) = socket.recv_from(&mut buf) else { break };
            if peer != target || n != PACKET_BYTES {
                continue;
            }
            let seq = u64::from_le_bytes(buf[16..24].try_into().unwrap());
            let Some(slot) = self.pending.get_mut(seq as usize % HISTORY) else { continue };
            if slot.as_ref().map(|v| v.as_slice()) != Some(&buf[..n]) {
                continue;
            }
            *slot = None;
            self.count += 1;
            self.last = Some(seq);
            if self.trace && (self.count == 1 || self.count % 16 == 0) {
                eprintln!("SoundLink exact replies={} seq={seq}", self.count);
            }
        }
    }
}

pub struct SoundLinkBridge {
    returns: ReturnMonitor,
    enabled: bool,
    mode: WireMode,
    port: u16,
    socket: Option<UdpSocket>,
    sequence: u64,
    tx_packets: u64,
    start_instant: Instant,
    last_error: Option<String>,
}

impl Default for SoundLinkBridge {
    fn default() -> Self {
        Self {
            returns: ReturnMonitor::default(),
            enabled: false,
            mode: WireMode::default(),
            port: DEFAULT_PORT,
            socket: None,
            sequence: 0,
            tx_packets: 0,
            start_instant: Instant::now(),
            last_error: None,
        }
    }
}

impl SoundLinkBridge {
    fn set_enabled(&mut self, enable: bool) -> Result<(), String> {
        self.returns = ReturnMonitor {
            trace: enable && std::env::var("LEVIATHAN_SOUNDLINK_TRACE").as_deref() == Ok("1"),
            ..Default::default()
        };
        if !enable {
            self.enabled = false;
            self.socket = None;
            self.last_error = None;
            return Ok(());
        }
        if self.socket.is_none() {
            let bind_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));
            let sock = UdpSocket::bind(bind_addr).map_err(|e| format!("UDP bind failed: {e}"))?;
            sock.set_nonblocking(true)
                .map_err(|e| format!("UDP nonblocking failed: {e}"))?;
            self.socket = Some(sock);
        }
        self.enabled = true;
        self.last_error = None;
        Ok(())
    }

    #[cfg(test)]
    fn set_port(&mut self, port: u16) {
        self.port = port.max(1);
    }

    pub fn emit_frame(&mut self, cv: &CvFrame, playing: bool) {
        if !self.enabled {
            return;
        }
        let Some(sock) = self.socket.as_ref() else {
            return;
        };
        self.sequence = self.sequence.wrapping_add(1);
        let timestamp_ns = self.start_instant.elapsed().as_nanos() as u64;
        let native;
        let legacy;
        let wire: &[u8] = match self.mode {
            WireMode::NativeV3 => {
                native = encode_packet(&build_packet(cv, playing, self.sequence, timestamp_ns));
                &native
            }
            WireMode::LegacyV2 => {
                legacy = encode_legacy_v2(build_packet(cv, playing, self.sequence, timestamp_ns));
                &legacy
            }
            WireMode::SnapshotV1 => {
                let config = leviathan_core::EngineConfig::default();
                legacy = match encode_snapshot_v1(
                    cv, playing, self.sequence, timestamp_ns, config.pitch_zero, config.v_high,
                ) {
                    Ok(wire) => wire,
                    Err(err) => {
                        self.last_error = Some(err.into());
                        return;
                    }
                };
                &legacy
            }
        };
        let target = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.port));
        if self.mode == WireMode::NativeV3 {
            self.returns.poll(sock, target);
        }
        match sock.send_to(wire, target) {
            Ok(sent) if sent == wire.len() => {
                if self.mode == WireMode::NativeV3 {
                    self.returns.sent(self.sequence, wire);
                }
                self.tx_packets = self.tx_packets.wrapping_add(1);
                self.last_error = None;
            }
            Ok(sent) => {
                self.last_error = Some(format!("Short UDP datagram ({sent}/{} B)", wire.len()));
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
            Err(err) => {
                self.last_error = Some(format!("UDP send error: {err}"));
            }
        }
    }

    pub fn menu_label(&self) -> &'static str {
        if self.last_error.is_some() {
            "SoundLink · Error"
        } else if self.enabled {
            "SoundLink · On"
        } else {
            "SoundLink"
        }
    }

    pub fn draw_controls(&mut self, ui: &mut egui::Ui) {
        let hover = match &self.last_error {
            Some(err) => format!("SoundLink UDP error: {err}"),
            None => format!(
                "Broadcast {} over loopback (sent: {})",
                self.mode.label(), self.tx_packets
            ),
        };
        if ui
            .selectable_label(self.enabled, "LINK")
            .on_hover_text(hover)
            .clicked()
        {
            let target_state = !self.enabled;
            if let Err(err) = self.set_enabled(target_state) {
                self.last_error = Some(err);
            }
        }
        // Changing protocol while active would send a mixed stream to the
        // same endpoint. Require the user to turn LINK off first.
        ui.add_enabled_ui(!self.enabled,|ui|{
            egui::ComboBox::from_id_salt("soundlink-wire-mode")
                .selected_text(self.mode.label())
                .show_ui(ui, |ui| {
                    for mode in WireMode::ALL {
                        ui.selectable_value(&mut self.mode, mode, mode.label());
                    }
                });
        });
        let mut port_val = self.port;
        if ui
            .add(egui::DragValue::new(&mut port_val).range(1024..=65535))
            .on_hover_text("Loopback UDP destination port")
            .changed()
        {
            self.port = port_val;
            self.returns = ReturnMonitor::default();
        }
        if self.enabled && self.mode == WireMode::NativeV3 {
            ui.label(format!("Exact replies: {}  Last sequence: {}", self.returns.count,
                self.returns.last.map_or_else(|| "—".into(), |n| n.to_string())));
        }
        if let Some(error) = &self.last_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn sound_link_packet_round_trips_eight_lanes_and_rejects_bad_headers() {
        let mut cv = CvFrame::default();
        cv.beat = 12.75;
        cv.gate_v[0] = 10.0;
        cv.velocity_v[0] = 8.5;
        cv.pitch_v[0] = -1.0;
        cv.locks[0] = leviathan_core::SoundLock {
            machine: 4,
            mask: 0b0101,
            values: [0.25, 0.0, 0.75, 0.0, 0.5, 0.0, 0.0, 1.0],
        };
        cv.gate_v[6] = 10.0;
        cv.pitch_v[7] = 2.0;

        let pkt = build_packet(&cv, true, 77, 123_456_789);
        let mut wire = encode_packet(&pkt);
        assert_eq!(wire.len(), PACKET_BYTES);
        let decoded = SoundLinkPacket::from_le_bytes(&wire).unwrap();
        assert_eq!(decoded, pkt);
        let legacy_wire = encode_legacy_v2(pkt);
        let legacy = SoundLinkPacket::from_le_bytes(&legacy_wire).unwrap();
        assert_eq!(legacy.lanes[..LEGACY_NUM_LANES], pkt.lanes[..LEGACY_NUM_LANES]);
        assert_eq!(legacy.lanes[LEGACY_NUM_LANES..], [SoundLane::default(); 2]);

        assert!(SoundLinkPacket::from_le_bytes(&wire[..PACKET_BYTES - 1]).is_err());

        wire[8] = 99;
        assert!(SoundLinkPacket::from_le_bytes(&wire).unwrap_err().contains("version"));

        wire[8..12].copy_from_slice(&SOUND_LINK_VERSION.to_le_bytes());
        wire[0] ^= 0xFF;
        assert!(SoundLinkPacket::from_le_bytes(&wire).unwrap_err().contains("magic"));
    }

    #[test]
    fn non_blocking_loopback_udp_bridge_transmits_valid_eight_lane_datagram() {
        let bind_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));
        let rx_sock = UdpSocket::bind(bind_addr).unwrap();
        rx_sock
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let rx_port = rx_sock.local_addr().unwrap().port();

        let mut bridge = SoundLinkBridge::default();
        bridge.set_port(rx_port);
        bridge.set_enabled(true).unwrap();

        let mut cv = CvFrame::default();
        cv.beat = 3.5;
        cv.gate_v[1] = 10.0;
        cv.pitch_v[1] = 0.5;
        cv.locks[1].machine = 1;
        cv.locks[1].mask = 0x03;
        cv.locks[1].values[0] = 0.42;

        bridge.emit_frame(&cv, true);
        assert_eq!(bridge.tx_packets, 1);

        let mut recv_buf = [0u8; 512];
        let (len, _) = rx_sock.recv_from(&mut recv_buf).unwrap();
        assert_eq!(len, PACKET_BYTES);

        let pkt = SoundLinkPacket::from_le_bytes(&recv_buf[..len]).unwrap();
        assert_eq!(pkt.magic, SOUND_LINK_MAGIC);
        assert_eq!(pkt.version, SOUND_LINK_VERSION);
        assert_eq!(pkt.bytes, PACKET_BYTES as u32);
        assert_eq!(pkt.sequence, 1);
        assert_eq!(pkt.playing, 1);
        assert!((pkt.beat - 3.5).abs() < 1e-12);
        assert_eq!(pkt.lanes[1].sound.machine, 1);
        assert_eq!(pkt.lanes[1].sound.mask, 0x03);
        assert!((pkt.lanes[1].sound.values[0] - 0.42).abs() < 1e-6);
    }

    #[test]
    fn snapshot_v1_golden_and_conversion(){
        let fixture=include_str!("../../../tests/fixtures/soundlink-udp-v1.txt");
        let golden=fixture.lines().find(|l|l.starts_with("active ")).unwrap().split_whitespace().nth(2).unwrap();
        let expected:Vec<u8>=(0..golden.len()).step_by(2).map(|i|u8::from_str_radix(&golden[i..i+2],16).unwrap()).collect();
        let mut cv=CvFrame::default();cv.beat=12.75;
        for i in 0..LEGACY_NUM_LANES{
            cv.locks[i].machine=if i==0{-1}else if i==5{191}else{(i*7) as i16};
            cv.locks[i].mask=(1<<i)|128;
            cv.locks[i].values=[123.0;8]; // absent values canonicalized
            cv.locks[i].values[i]=if i==0{-0.0}else{(i+1) as f32/8.0};
            cv.locks[i].values[7]=1.0;
            cv.gate_v[i]=if i%2==0{10.0}else{0.0};
            cv.velocity_v[i]=(i*2) as f32;
            cv.pitch_v[i]=(i as f32-2.0)*0.5;
        }
        let wire=encode_snapshot_v1(&cv,true,0x0102030405060708,0x1112131415161718,60,10.0).unwrap();
        assert_eq!(wire.as_slice(),expected.as_slice());
        let decoded = SoundLinkPacket::from_le_bytes(&wire).unwrap();
        assert_eq!(decoded.lanes[LEGACY_NUM_LANES..], [SoundLane::default(); 2]);
        for i in 0..LEGACY_NUM_LANES{cv.gate_v[i]*=0.5;cv.velocity_v[i]*=0.5;cv.pitch_v[i]+=1.0;}
        assert_eq!(encode_snapshot_v1(&cv,true,0x0102030405060708,0x1112131415161718,48,5.0).unwrap(),wire);
        cv.locks[0].values[0]=127.0;
        assert!(encode_snapshot_v1(&cv,true,1,0,48,5.0).is_err());
    }
    #[test]
    fn snapshot_mode_sends_only_new_wire(){
        let rx=UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut bridge=SoundLinkBridge::default();
        assert_eq!(bridge.mode,WireMode::NativeV3);
        bridge.mode=WireMode::SnapshotV1;
        bridge.set_port(rx.local_addr().unwrap().port());
        bridge.set_enabled(true).unwrap();
        bridge.emit_frame(&CvFrame::default(),false);
        let mut bytes=[0;512];let (n,_)=rx.recv_from(&mut bytes).unwrap();
        assert_eq!(n,336);assert_eq!(&bytes[..8],b"GORGLNK2");
        assert_eq!(bridge.tx_packets,1);
        rx.set_nonblocking(true).unwrap();
        assert_eq!(rx.recv_from(&mut bytes).unwrap_err().kind(),io::ErrorKind::WouldBlock);
    }

    #[test]
    fn link_controls_render_headlessly_without_error() {
        let ctx = egui::Context::default();
        let mut bridge = SoundLinkBridge::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                bridge.draw_controls(ui);
            });
        });
        assert!(!bridge.enabled);
    }

    #[test]
    fn native_reply_is_exact_one_shot_and_peer_bound() {
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        let other = UdpSocket::bind("127.0.0.1:0").unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut bridge = SoundLinkBridge::default();
        bridge.set_port(peer.local_addr().unwrap().port());
        bridge.set_enabled(true).unwrap();
        bridge.emit_frame(&CvFrame::default(), true);
        let mut buf = [0; PACKET_BYTES + 1];
        let (n, addr) = peer.recv_from(&mut buf).unwrap();
        assert_eq!(n, PACKET_BYTES);
        other.send_to(&buf[..n], addr).unwrap();
        peer.send_to(&buf, addr).unwrap();
        peer.send_to(&buf[..n-1], addr).unwrap();
        buf[90] ^= 1;
        peer.send_to(&buf[..n], addr).unwrap();
        bridge.emit_frame(&CvFrame::default(), true);
        assert_eq!(bridge.returns.count, 0);
        buf[90] ^= 1;
        for _ in 0..2 { peer.send_to(&buf[..n], addr).unwrap(); }
        bridge.emit_frame(&CvFrame::default(), true);
        assert_eq!((bridge.returns.count, bridge.returns.last), (1, Some(1)));
        bridge.set_enabled(false).unwrap();
        assert!(bridge.returns.pending.is_empty());
    }
}
