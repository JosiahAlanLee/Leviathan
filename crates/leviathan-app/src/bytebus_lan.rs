//! State-only ByteBus LAN. No sockets on the audio thread.
use std::{net::{SocketAddr, SocketAddrV4, UdpSocket}, time::{Duration, Instant}, hash::{BuildHasher, Hasher}, collections::hash_map::RandomState};
use eframe::egui;

const LEASE: Duration = Duration::from_millis(750);
const PERIOD: Duration = Duration::from_millis(40);
const MAX: u64 = i64::MAX as u64;
const HEALTH_PERIOD: Duration = Duration::from_secs(1);

fn health_wire(kind: u8, flags: u8, stream: u16, session: u64, seq: u64, micros: u64, received: u64) -> [u8; 64] {
    let mut b = [0xff; 64];
    b[..4].copy_from_slice(b"BBC1");
    b[4] = kind;
    b[5] = flags;
    b[6..8].copy_from_slice(&stream.to_le_bytes());
    for (i, v) in [session, seq, micros, received].into_iter().enumerate() {
        b[8+i*8..16+i*8].copy_from_slice(&v.to_le_bytes());
    }
    // No equivalent portable audio timing metrics are exposed yet.
    b
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Frame { word: Option<u8>, stream: u16, session: u64, seq: u64, publications: u64, micros: u64 }
impl Frame {
    fn encode(self) -> [u8;40] {
        let mut b = [0;40]; b[..4].copy_from_slice(b"BBL1");
        b[4] = u8::from(self.word.is_some()); b[5] = self.word.unwrap_or(0);
        b[6..8].copy_from_slice(&self.stream.to_le_bytes());
        for (i,v) in [self.session,self.seq,self.publications,self.micros].into_iter().enumerate() {
            b[8+i*8..16+i*8].copy_from_slice(&v.to_le_bytes());
        }
        b
    }
    fn decode(b: &[u8]) -> Option<Self> {
        if b.len()!=40 || &b[..4]!=b"BBL1" || b[4]>1 || (b[4]==0 && b[5]!=0) {return None}
        let n = |i:usize| u64::from_le_bytes(b[i..i+8].try_into().unwrap());
        let f = Self {word:(b[4]==1).then_some(b[5]),stream:u16::from_le_bytes(b[6..8].try_into().unwrap()),session:n(8),seq:n(16),publications:n(24),micros:n(32)};
        (f.stream!=0 && f.session!=0 && f.seq!=0 && [f.session,f.seq,f.publications,f.micros].iter().all(|v|*v<=MAX)).then_some(f)
    }
}
#[derive(Default)]
struct Receiver { last: Option<(Frame,Instant)>, retired: Vec<u64> }
impl Receiver {
    fn accept(&mut self,f:Frame, now:Instant) -> bool {
        if let Some((last,at))=self.last {
            if last.session==f.session {
                if f.seq<=last.seq || f.publications<last.publications || f.micros<last.micros{return false}
            } else {
                if now.saturating_duration_since(at)<LEASE || self.retired.contains(&f.session){return false}
                if self.retired.len()>=64{self.retired.remove(0);}
                self.retired.push(last.session);
            }
        }
        self.last=Some((f,now)); true
    }
    fn word(&self,now:Instant)->Option<u8>{
        self.last.filter(|(_,at)|now.saturating_duration_since(*at)<LEASE).and_then(|(f,_)|f.word)
    }
}
fn endpoint(s:&str)->Result<SocketAddrV4,String>{
    let a=s.parse::<SocketAddrV4>().map_err(|_|"Expected private IPv4:port".to_string())?;
    let ip=a.ip();
    if a.port()==0 || !(ip.is_private()||ip.is_loopback()||ip.is_link_local()){return Err("Private IPv4 and nonzero port required".into())}
    Ok(a)
}
struct Link {
    socket:UdpSocket,peer:SocketAddrV4,tx:u16,rx:u16,session:u64,seq:u64,
    start:Instant,sent:Option<Instant>,receiver:Receiver,local:Option<u8>,publications:u64,
    health_sent:Option<Instant>, health_seq:u64, received:u64, health_requested:bool,
}
impl Link {
    fn open(bind:SocketAddrV4,peer:SocketAddrV4,tx:u16,rx:u16)->Result<Self,String>{
        if bind==peer||tx==0||rx==0{return Err("Distinct endpoints; nonzero streams required".into())}
        let socket=UdpSocket::bind(bind).map_err(|e|e.to_string())?;
        socket.set_nonblocking(true).map_err(|e|e.to_string())?;
        let session=(RandomState::new().build_hasher().finish()&MAX).max(1);
        Ok(Self{socket,peer,tx,rx,session,seq:0,start:Instant::now(),sent:None,receiver:Receiver::default(),local:None,publications:0,health_sent:None,health_seq:0,received:0,health_requested:false})
    }
    fn send(&mut self,word:Option<u8>,now:Instant)->Result<(),String>{
        self.seq+=1;
        let f=Frame{word,stream:self.tx,session:self.session,seq:self.seq,publications:self.publications,micros:now.saturating_duration_since(self.start).as_micros().min(MAX as u128) as u64};
        self.socket.send_to(&f.encode(),self.peer).map_err(|e|e.to_string())?;
        self.sent=Some(now);Ok(())
    }
    fn poll(&mut self,word:Option<u8>,publications:u64,now:Instant)->Result<(),String>{
        self.local=word;self.publications=self.publications.max(publications);
        if self.sent.is_none_or(|at|now.saturating_duration_since(at)>=PERIOD){self.send(word,now)?;}
        let mut b=[0;65];
        for _ in 0..64 {
            match self.socket.recv_from(&mut b) {
                Ok((n,src))=>if src==SocketAddr::V4(self.peer) {
                    if n == 40 && &b[..4] == b"BBQ1" && b[4..6] == [0,0]
                        && b[6..8] == self.tx.to_le_bytes()
                        && b[8..16] == self.session.to_le_bytes()
                        && b[16..40].iter().all(|&v| v == 0) {
                        self.health_requested = true;
                    }
                    if let Some(f)=Frame::decode(&b[..n]).filter(|f|f.stream==self.rx){if self.receiver.accept(f,now) { self.received = self.received.saturating_add(1).min(MAX); }}
                },
                Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>break,
                Err(e)=>return Err(e.to_string())
            }
        }
        Ok(())
    }
}
pub struct Lan {
    bind:String,peer:String,tx:u16,rx:u16,receive:bool,open:bool,link:Option<Link>,status:String,
}
impl Default for Lan {
    fn default()->Self{Self{bind:"127.0.0.1:9489".into(),peer:"127.0.0.1:9488".into(),tx:1,rx:3,receive:false,open:false,link:None,status:"Off".into()}}
}
impl Lan {
    pub fn tick(&mut self,ctx:&egui::Context,word:Option<u8>,publications:u64)->Option<u8>{
        let now=Instant::now();
        if let Some(link)=&mut self.link {
            ctx.request_repaint_after(PERIOD);
            if let Err(e)=link.poll(word,publications,now){self.status=e;self.link=None;return None}
            let remote=link.receiver.word(now);
            if link.health_requested && link.health_sent.is_none_or(|at| now.saturating_duration_since(at) >= HEALTH_PERIOD) {
                link.health_requested = false;
                link.health_sent = Some(now);
                link.health_seq = link.health_seq.saturating_add(1).min(MAX);
                let flags = u8::from(self.receive) | (u8::from(remote.is_some()) << 1);
                let micros = now.saturating_duration_since(link.start).as_micros().min(MAX as u128) as u64;
                let wire = health_wire(1, flags, link.tx, link.session, link.health_seq, micros, link.received);
                // Best-effort management telemetry: a failed health send must not stop BBL1.
                let _ = link.socket.send_to(&wire, link.peer);
            }
            self.status=format!("TX {} / RX {}",
                word.map_or_else(||"—".into(),|w|format!("{w:02X}")),
                remote.map_or_else(||"—".into(),|w|format!("{w:02X}")));
            if self.receive{return remote}
        }
        None
    }
    pub fn connected(&self) -> bool {
        self.link.is_some()
    }

    pub fn button(&mut self,ui:&mut egui::Ui){
        if ui.selectable_label(self.link.is_some(),"ByteBus LAN").clicked(){self.open=!self.open;}
    }

    pub fn show_window(&mut self, ctx: &egui::Context) {
        if !self.open{return}
        let mut open=self.open;
        egui::Window::new("ByteBus LAN v1").open(&mut open).show(ctx,|ui|{
            ui.label("Trusted private LAN; held words, not remote clock.");
            ui.add_enabled_ui(self.link.is_none(),|ui|{
                ui.label("Local bind IPv4:port");ui.text_edit_singleline(&mut self.bind);
                ui.label("Peer / relay IPv4:port");ui.text_edit_singleline(&mut self.peer);
                ui.horizontal(|ui|{
                    ui.label("TX stream");ui.add(egui::DragValue::new(&mut self.tx).range(1..=65535));
                    ui.label("RX stream");ui.add(egui::DragValue::new(&mut self.rx).range(1..=65535));
                });
            });
            ui.checkbox(&mut self.receive,"Use remote word for live synthesis (local clock)");
            if self.link.is_none(){
                if ui.button("Start").clicked(){
                    match endpoint(&self.bind).and_then(|b|endpoint(&self.peer).and_then(|p|Link::open(b,p,self.tx,self.rx))){
                        Ok(l)=>{self.link=Some(l);self.status="Listening".into();}
                        Err(e)=>self.status=e,
                    }
                }
            }else if ui.button("Stop").clicked(){
                if let Some(mut l)=self.link.take(){let _=l.send(None,Instant::now());}
                self.status="Off".into();
            }
            ui.label(&self.status);
        });
        self.open=open;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn health_vector() {
        let b = health_wire(1, 3, 0x1234, 1, 2, 3, 4);
        assert_eq!(&b[..8], &[0x42,0x42,0x43,0x31,1,3,0x34,0x12]);
        for (i, n) in [1u64,2,3,4].into_iter().enumerate() {
            assert_eq!(&b[8+i*8..16+i*8], &n.to_le_bytes());
        }
        assert_eq!(&b[40..], &[0xff;24]);
        assert!(Frame::decode(&b).is_none());
    }
    #[test] fn vector(){
        let f=Frame{word:Some(0),stream:0x1234,session:1,seq:2,publications:3,micros:4};
        let expected=[0x42,0x42,0x4c,0x31,1,0,0x34,0x12,1,0,0,0,0,0,0,0,2,0,0,0,0,0,0,0,3,0,0,0,0,0,0,0,4,0,0,0,0,0,0,0];
        assert_eq!(f.encode(),expected);assert_eq!(Frame::decode(&expected),Some(f));
        assert_eq!(Frame::decode(&expected[..39]),None);
    }
    #[test] fn lease_and_zero(){
        let t=Instant::now();let mut r=Receiver::default();
        let f=Frame{word:Some(0),stream:1,session:1,seq:1,publications:0,micros:0};
        assert!(r.accept(f,t));assert_eq!(r.word(t),Some(0));
        assert!(!r.accept(f,t+Duration::from_millis(700)));
        assert_eq!(r.word(t+LEASE),None);
        assert!(r.accept(Frame{session:2,..f},t+LEASE));
        assert!(!r.accept(Frame{seq:2,..f},t+LEASE*2));
    }
    #[test] fn loopback(){
        let target=UdpSocket::bind("127.0.0.1:0").unwrap();target.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let SocketAddr::V4(peer)=target.local_addr().unwrap() else {panic!()};
        let mut l=Link::open("127.0.0.1:0".parse().unwrap(),peer,1,2).unwrap();
        let local=l.socket.local_addr().unwrap();let now=Instant::now();
        l.poll(Some(0),7,now).unwrap();
        let mut bytes=[0;41];let(n,_)=target.recv_from(&mut bytes).unwrap();
        let f=Frame::decode(&bytes[..n]).unwrap();assert_eq!(f.word,Some(0));assert_eq!(f.publications,7);
        target.send_to(&Frame{word:Some(165),stream:2,session:1,seq:1,publications:0,micros:0}.encode(),local).unwrap();
        for _ in 0..100 {l.poll(Some(0),7,Instant::now()).unwrap();if l.receiver.word(Instant::now())==Some(165){return}std::thread::sleep(Duration::from_millis(1));}
        panic!("No loopback response");
    }
}
