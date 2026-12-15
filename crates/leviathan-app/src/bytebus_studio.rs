//! Independent studio session editor. Relay runs as its own process.
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, io::{Read, Write}, net::SocketAddrV4, path::{Path, PathBuf}, time::{Duration, Instant, SystemTime}};

const LIMIT: u64 = 262144;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Node { id: u16, name: String, endpoint: String, tx: u16, rx: u16 }
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all="snake_case")]
enum Operation { #[default] Identity, Invert, And, Xor }
impl Operation {
    fn label(self)->&'static str {match self {Self::Identity=>"Identity",Self::Invert=>"Invert",Self::And=>"AND mask",Self::Xor=>"XOR mask"}}
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Route { source:u16, destination:u16, operation:Operation, mask:u8 }
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Session { version:u8, revision:u64, name:String, bind:String, nodes:Vec<Node>, routes:Vec<Route> }
fn address(text:&str)->Result<SocketAddrV4,String> {
    let a=text.parse::<SocketAddrV4>().map_err(|_| format!("Invalid IPv4:port: {text}"))?;
    let ip=a.ip();
    if a.port()==0 || !(ip.is_private() || ip.is_loopback() || ip.is_link_local()) {return Err("Private IPv4 and nonzero port only".into())}
    Ok(a)
}
impl Default for Session {
    fn default()->Self {
        Self {version:1,revision:0,name:"Studio".into(),bind:"127.0.0.1:9488".into(),
            nodes:["Leviathan","Gorgon","Droid"].iter().enumerate().map(|(i,n)| Node{
                id:i as u16+1,name:(*n).into(),endpoint:format!("127.0.0.1:{}",9489+i),tx:i as u16+1,rx:101+i as u16
            }).collect(),routes:Vec::new()}
    }
}
impl Session {
    fn validate(&self)->Result<(),String>{
        if self.version!=1 || self.revision>i64::MAX as u64 || self.name.trim().is_empty() || self.name.trim().chars().count()>128 {return Err("Invalid session version, name or revision".into())}
        let bind=address(&self.bind)?;
        if self.nodes.is_empty() || self.nodes.len()>32 || self.routes.len()>32 {return Err("1–32 nodes, at most 32 routes".into())}
        let (mut ids,mut names,mut addrs)=(HashSet::new(),HashSet::new(),HashSet::new());
        for n in &self.nodes {
            let a=address(&n.endpoint)?;
            if n.id==0 || !ids.insert(n.id) || n.name.trim().is_empty() || n.name.trim().chars().count()>64 || !names.insert(n.name.trim()) || !addrs.insert(a) || a==bind || n.tx==0 || n.rx==0 {
                return Err(format!("Invalid or duplicate node: {}",n.name))
            }
        }
        let mut writers=HashSet::new();
        for r in &self.routes {
            if r.source==r.destination || !ids.contains(&r.source) || !ids.contains(&r.destination) || !writers.insert(r.destination) {
                return Err("Unknown node, self-route or multiple writers".into())
            }
        }
        Ok(())
    }
    fn connect(&mut self,source:u16,destination:u16){
        if source==destination{return}
        if let Some(r)=self.routes.iter_mut().find(|r|r.destination==destination){
            if r.source==source{return}
            *r=Route{source,destination,operation:Operation::Identity,mask:255};
        } else {self.routes.push(Route{source,destination,operation:Operation::Identity,mask:255});}
    }
    fn disconnect(&mut self,dst:u16){self.routes.retain(|r|r.destination!=dst);}
    fn remove(&mut self,id:u16){self.nodes.retain(|n|n.id!=id);self.routes.retain(|r|r.source!=id&&r.destination!=id);}
    fn add(&mut self){
        if self.nodes.len()>=32{return}
        let id=(1..=u16::MAX).find(|id|!self.nodes.iter().any(|n|n.id==*id)).unwrap();
        let port=(9492..=65535u16).find(|p|!self.nodes.iter().any(|n|n.endpoint==format!("127.0.0.1:{p}"))).unwrap();
        self.nodes.push(Node{id,name:format!("Node {id}"),endpoint:format!("127.0.0.1:{port}"),tx:id,rx:100u16.saturating_add(id)});
    }
    fn cycle(&self)->bool{
        for n in &self.nodes{
            let mut seen=HashSet::new();
            let mut cursor=n.id;
            while let Some(r)=self.routes.iter().find(|r|r.destination==cursor){
                if !seen.insert(cursor){return true}
                cursor=r.source;
            }
        }
        false
    }
}
fn read_json<T:serde::de::DeserializeOwned>(path:&Path)->Result<T,String>{
    let mut data=Vec::new();
    fs::File::open(path).map_err(|e|e.to_string())?.take(LIMIT+1).read_to_end(&mut data).map_err(|e|e.to_string())?;
    if data.len() as u64>LIMIT{return Err("File too large".into())}
    serde_json::from_slice(&data).map_err(|e|e.to_string())
}
fn save_atomic(path:&Path, data:&Session)->Result<(),String>{
    data.validate()?;
    let bytes=serde_json::to_vec_pretty(data).map_err(|e|e.to_string())?;
    let file=path.file_name().and_then(|n|n.to_str()).ok_or("Invalid session filename")?;
    let tmp=path.with_file_name(format!(".{file}.{}.{}.tmp",std::process::id(),SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos()));
    let result=(||->std::io::Result<()>{
        let mut f=fs::OpenOptions::new().create_new(true).write(true).open(&tmp)?;
        f.write_all(&bytes)?;f.sync_all()?;drop(f);fs::rename(&tmp,path)
    })();
    if result.is_err(){let _=fs::remove_file(&tmp);}
    result.map_err(|e|e.to_string())
}
#[derive(Deserialize)]
struct Status { version:u8, revision:u64, name:String, error:Option<String>, nodes:Vec<NodeStatus>, #[serde(default)] relay_host_pressure_avg10:Option<HostPressure> }
#[derive(Deserialize)]
struct HostPressure { cpu:Option<f32>, memory:Option<f32>, io:Option<f32> }
#[derive(Deserialize)]
struct NodeStatus { id:u16, word:Option<u8>, output_word:Option<u8>, online:bool, age_ms:Option<u64>, accepted:u64, gaps:u64, rejected:u64, sent:u64, send_errors:u64, #[serde(default)] health:Option<ClientHealth>, #[serde(default)] health_rejected:u64 }
#[derive(Deserialize)]
struct ClientHealth {
    client:String, age_ms:u64, online:bool, receive_selected:bool, remote_valid:bool,
    received:u64, uptime_ms:u64, callbacks:Option<u64>, deadline_misses:Option<u64>,
    xruns:Option<u32>, load_p99_permille:Option<u32>,
}
pub struct StudioUi {
    open:bool, path:String, session:Session, saved:Option<Session>, status:Option<Status>, status_error:String, message:String, last_poll:Option<Instant>, tab:u8, selected:u16,
}
impl Default for StudioUi {
    fn default()->Self{Self{open:false,path:"bytebus-studio.json".into(),session:Session::default(),saved:None,status:None,status_error:"No relay status".into(),message:String::new(),last_poll:None,tab:0,selected:1}}
}
impl StudioUi {
    fn path(&self)->PathBuf{PathBuf::from(self.path.trim())}
    fn load(&mut self){
        match read_json::<Session>(&self.path()).and_then(|s|{s.validate()?;Ok(s)}){
            Ok(s)=>{self.session=s.clone();self.saved=Some(s);self.message="Loaded studio session; no hardware connection changed".into();}
            Err(e)=>self.message=e,
        }
    }
    fn apply(&mut self){
        let path=self.path();
        let mut next=self.session.clone();
        let existing=if path.exists(){match read_json::<Session>(&path).and_then(|s|{s.validate()?;Ok(s)}){Ok(s)=>s.revision,Err(e)=>{self.message=format!("Refusing to replace unreadable session: {e}");return}}}else{0};
        let revision=next.revision.max(existing).checked_add(1);
        let Some(rev)=revision.filter(|v|*v<=i64::MAX as u64) else {self.message="Revision exhausted".into();return};
        next.revision=rev;
        match save_atomic(&path,&next){
            Ok(())=>{self.session=next.clone();self.saved=Some(next);self.message="Saved / applied to relay session file".into();}
            Err(e)=>self.message=e,
        }
    }
    fn poll(&mut self){
        let now=Instant::now();
        if self.last_poll.is_some_and(|t|now.duration_since(t)<Duration::from_millis(250)){return}
        self.last_poll=Some(now);
        let path=PathBuf::from(format!("{}.status.json",self.path.trim()));
        let result=(||{
            let age=fs::metadata(&path).map_err(|_|"Relay status unavailable".to_string())?.modified().map_err(|e|e.to_string())?.elapsed().map_err(|_|"Status timestamp invalid".to_string())?;
            if age>Duration::from_secs(2){return Err("Relay status stale".to_string())}
            let status=read_json::<Status>(&path)?;
            if status.version!=1||status.nodes.len()>32{return Err("Invalid status".into())}
            Ok(status)
        })();
        match result {Ok(s)=>{self.status_error.clear();self.status=Some(s);},Err(e)=>{self.status_error=e;self.status=None;}}
    }
    pub fn button(&mut self,ui:&mut egui::Ui){
        if ui.button("Studio control plane").clicked(){self.open=!self.open;}
    }

    pub fn show_window(&mut self, ctx: &egui::Context) {
        if !self.open{return}
        self.poll();ctx.request_repaint_after(Duration::from_millis(250));
        let mut open=self.open;
        egui::Window::new("ByteBus Studio · Control plane").open(&mut open).default_width(760.0).default_height(560.0).resizable(true).show(ctx,|ui|{
            ui.label("Independent control plane · BBL1 state routing · BBC1 health · local clocks");
            ui.horizontal(|ui|{ui.label("Session file");ui.text_edit_singleline(&mut self.path);if ui.button("Load").clicked(){self.load();}if ui.button("Save / apply").clicked(){self.apply();}});
            ui.horizontal(|ui|{ui.label("Session");ui.text_edit_singleline(&mut self.session.name);ui.label("Relay");ui.text_edit_singleline(&mut self.session.bind);});
            if self.saved.as_ref()!=Some(&self.session){ui.colored_label(egui::Color32::YELLOW,"Unapplied edits");}
            if let Err(e)=self.session.validate(){ui.colored_label(egui::Color32::LIGHT_RED,e);}
            if self.session.cycle(){ui.colored_label(egui::Color32::YELLOW,"Feedback cycle: delayed network state, not a sample-synchronous loop.");}
            ui.label(&self.message);
            if let Some(s)=&self.status {
                ui.label(format!("Relay: {} · revision {}",s.name,s.revision));
                if self.saved.as_ref().is_none_or(|p|p.revision!=s.revision||p.name!=s.name){ui.colored_label(egui::Color32::YELLOW,"Relay status does not match saved session");}
                if let Some(e)=&s.error{ui.colored_label(egui::Color32::LIGHT_RED,format!("Relay kept last valid graph: {e}"));}
            }else{ui.label(&self.status_error);}
            ui.horizontal(|ui|{for (i,name) in ["Topology","Matrix","Inspector"].iter().enumerate(){ui.selectable_value(&mut self.tab,i as u8,*name);}});
            egui::ScrollArea::both().max_height(460.0).show(ui,|ui|match self.tab{0=>self.topology(ui),1=>self.matrix(ui),_=>self.inspector(ui)});
        });
        self.open=open;
    }
    fn topology(&mut self,ui:&mut egui::Ui){
        ui.label("Set each peer's bind, TX, RX and relay address once. Repatch without changing RX.");
        let mut remove=None;
        for n in &mut self.session.nodes{
            ui.group(|ui|{
                ui.horizontal(|ui|{ui.label(format!("#{}",n.id));ui.text_edit_singleline(&mut n.name);if ui.button("Remove").clicked(){remove=Some(n.id);}});
                ui.horizontal_wrapped(|ui|{ui.label("Bind");ui.text_edit_singleline(&mut n.endpoint);ui.label("TX");ui.add(egui::DragValue::new(&mut n.tx).range(1..=65535));ui.label("RX");ui.add(egui::DragValue::new(&mut n.rx).range(1..=65535));});
                if ui.button("Copy peer settings").clicked(){ui.ctx().copy_text(format!("bind={}\npeer={}\ntx={}\nrx={}",n.endpoint,self.session.bind,n.tx,n.rx));}
            });
        }
        if let Some(id)=remove{if self.session.nodes.len()>1{self.session.remove(id);}}
        if ui.add_enabled(self.session.nodes.len()<32,egui::Button::new("Add node")).clicked(){self.session.add();}
    }
    fn matrix(&mut self,ui:&mut egui::Ui){
        ui.label("Columns publish; rows receive. Click to connect or clear. One writer per destination.");
        let nodes=self.session.nodes.clone();
        egui::Grid::new("studio-matrix").striped(true).show(ui,|ui|{
            ui.label("RX ↓ / TX →");for n in &nodes{ui.label(&n.name);}ui.end_row();
            for dst in &nodes{
                ui.label(&dst.name);
                for src in &nodes{
                    let on=self.session.routes.iter().any(|r|r.source==src.id&&r.destination==dst.id);
                    if ui.add_enabled(src.id!=dst.id,egui::Button::new(if on{"●"}else{"·"}).selected(on)).clicked(){
                        if on{self.session.disconnect(dst.id);}else{self.session.connect(src.id,dst.id);}
                    }
                }
                ui.end_row();
            }
        });
        ui.separator();
        for r in &mut self.session.routes {
            let source=nodes.iter().find(|n|n.id==r.source).map(|n|n.name.as_str()).unwrap_or("?");
            let dest=nodes.iter().find(|n|n.id==r.destination).map(|n|n.name.as_str()).unwrap_or("?");
            ui.horizontal(|ui|{
                ui.label(format!("{source} → {dest}"));
                egui::ComboBox::from_id_salt(("studio-op",r.destination)).selected_text(r.operation.label()).show_ui(ui,|ui|{
                    for op in [Operation::Identity,Operation::Invert,Operation::And,Operation::Xor]{ui.selectable_value(&mut r.operation,op,op.label());}
                });
                if matches!(r.operation,Operation::And|Operation::Xor){ui.add(egui::DragValue::new(&mut r.mask).range(0..=255));}
            });
        }
    }
    fn inspector(&mut self,ui:&mut egui::Ui){
        let Some(s)=&self.status else{ui.label("Run the independent relay with this session file to inspect live signals.");return};
        if let Some(p)=&s.relay_host_pressure_avg10 {
            let fmt=|v:Option<f32>|v.map_or("Unavailable".into(),|x|format!("{x:.2}%"));
            ui.label(format!("Relay host kernel PSI (some, avg10): CPU {} · memory {} · I/O {}",fmt(p.cpu),fmt(p.memory),fmt(p.io)));
        }
        for n in &s.nodes {
            let name=self.saved.as_ref().and_then(|p|p.nodes.iter().find(|x|x.id==n.id)).map(|x|x.name.as_str()).unwrap_or("Unknown node");
            ui.horizontal(|ui|{ui.selectable_value(&mut self.selected,n.id,name);ui.label(if n.online{"Online"}else{"Offline"});ui.monospace(format!("TX {} · RX {}",word(n.word),word(n.output_word)));});
        }
        if let Some(n)=s.nodes.iter().find(|n|n.id==self.selected){
            ui.separator();ui.label(format!("Word {} · age {} ms",word(n.word),n.age_ms.map_or("—".into(),|v|v.to_string())));
            ui.horizontal(|ui|{for i in (0..8).rev(){let bit=n.word.map(|w|(w>>i)&1);ui.group(|ui|{ui.label(format!("D{i}"));ui.monospace(bit.map_or("—".into(),|b|b.to_string()));});}});
            ui.label(format!("Packets accepted {} · sequence gaps {} · rejected {}",n.accepted,n.gaps,n.rejected));
            ui.label(format!("Relay datagrams sent {} · send errors {}",n.sent,n.send_errors));
            ui.label("Age is local relay receipt age; sequence gaps are not measured one-way latency.");
            ui.separator();
            ui.label("Client-reported health (BBC1)");
            if let Some(h)=&n.health {
                ui.label(format!("{} · {} · receipt age {} ms · LAN uptime {} s", h.client, if h.online {"Fresh"} else {"Stale"}, h.age_ms, h.uptime_ms/1000));
                ui.label(format!("Receive selected: {} · remote word valid: {} · accepted inbound states: {}", h.receive_selected, h.remote_valid, h.received));
                let count=|v:Option<u64>|v.map_or("Unavailable".to_string(),|n|n.to_string());
                ui.label(format!("Audio callbacks {} · deadline misses {} · xruns {}", count(h.callbacks), count(h.deadline_misses), count(h.xruns.map(u64::from))));
                ui.label(format!("Callback load p99: {}", h.load_p99_permille.map_or("Unavailable".into(),|v|format!("{:.1}% (upper histogram bin)", v as f32/10.0))));
                ui.label("Audio counters may reset with the audio stream; not relay counters. Stale values are historical.");
            }else{ui.label("No health report for current session (legacy client or not yet received).");}
            ui.label(format!("Rejected health reports: {}", n.health_rejected));
        }
    }
}
fn word(v:Option<u8>)->String{v.map_or("—".into(),|w|format!("{w:02X} ({w})"))}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn routes_replace_and_clear(){let mut s=Session::default();s.connect(1,2);s.connect(3,2);assert_eq!(s.routes.len(),1);assert_eq!(s.routes[0].source,3);assert!(s.validate().is_ok());s.connect(2,3);assert!(s.cycle());s.remove(3);assert!(s.routes.is_empty());}
    #[test]fn validation(){let mut s=Session::default();s.nodes[1].endpoint=s.nodes[0].endpoint.clone();assert!(s.validate().is_err());let mut s=Session::default();s.routes.push(Route{source:1,destination:1,operation:Operation::Identity,mask:255});assert!(s.validate().is_err());}
    #[test]fn session_roundtrip(){let s=Session::default();let bytes=serde_json::to_vec(&s).unwrap();let other:Session=serde_json::from_slice(&bytes).unwrap();assert_eq!(s,other);}
    #[test]fn headless(){let ctx=egui::Context::default();let mut panel=StudioUi::default();panel.open=true;let _=ctx.run(egui::RawInput::default(),|ctx|{egui::CentralPanel::default().show(ctx,|ui|{panel.button(ui);panel.show_window(ui.ctx());});});}
}
