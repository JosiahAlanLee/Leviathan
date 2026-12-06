//! Host-owned, preallocated live splice delay storage and persistent controls.
use std::cell::RefCell;
use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::{SynthRack,splice_insert::{LaneSplice,LaneSpliceStorage,SpliceBank},jungle_splice::SpliceError};
use serde::{Serialize,Deserialize};

#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct SpliceLane {
    enabled:bool,pitch_ratio:f32,note_tracking:bool,cycle_ms:f32,wet:f32,
}
impl Default for SpliceLane{
    fn default()->Self{Self{enabled:false,pitch_ratio:1.0,note_tracking:false,cycle_ms:18.0,wet:1.0}}
}
impl SpliceLane{
    fn runtime(self)->LaneSplice{LaneSplice{enabled:self.enabled,pitch_ratio:self.pitch_ratio,
        note_tracking:self.note_tracking,cycle_ms:self.cycle_ms,wet:self.wet}}
}
#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct SpliceSettings{
    version: u8,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    lanes: [SpliceLane; NUM_LANES],
}
impl Default for SpliceSettings{
    fn default()->Self{Self{version:1,lanes:[SpliceLane::default();NUM_LANES]}}
}
impl SpliceSettings{
    pub fn is_default(&self)->bool{*self==Self::default()}
    pub fn is_valid(&self)->bool{self.version==1&&self.lanes.iter().all(|l|l.runtime().is_valid())}
    pub fn any_enabled(&self)->bool{self.lanes.iter().any(|l|l.enabled)}
    pub fn apply(self,rack:&mut SynthRack){for (i,l) in self.lanes.into_iter().enumerate(){rack.set_lane_splice(i,l.runtime());}}
    #[cfg(test)]
    pub fn test_enabled(&mut self,lane:usize){self.lanes[lane]=SpliceLane{enabled:true,pitch_ratio:1.5,cycle_ms:20.0,wet:0.8,..Default::default()};}
    #[cfg(test)]
    pub fn test_note_tracking(&mut self,lane:usize){self.lanes[lane].note_tracking=true;}
}

/// Allocated once on host construction, never from the render loop.
/// The RefCell borrow is synchronous and only used on the owning thread.
pub struct SpliceHost{
    state:RefCell<(SpliceBank,Box<[[f32;2]]>)>,
}
impl SpliceHost{
    pub fn new(rate:f32)->Self{
        Self{state:RefCell::new((SpliceBank::default(),vec![[0.0;2];SpliceBank::total_frames(rate)].into_boxed_slice()))}
    }
}
impl LaneSpliceStorage for SpliceHost{
    fn process(&self,lane:usize,epoch:u64,settings:LaneSplice,input:[f32;2],rate:f32,note_ratio:f32)
        ->Result<[f32;2],SpliceError>{
        let mut state=self.state.borrow_mut();
        let (bank,history)=&mut *state;
        bank.process(lane,epoch,settings,input,rate,note_ratio,history)
    }
}
#[derive(Default)]
pub struct SpliceUi{open:bool,lane:usize,draft:SpliceLane}
impl SpliceUi{
    pub fn reset(&mut self){*self=Self::default();}
    pub fn button(&mut self,ui:&mut egui::Ui,lane:usize,settings:&SpliceSettings){
        let label=if settings.lanes[lane].enabled{"Live pitch splice · On…"}else{"Live pitch splice…"};
        if ui.button(label).clicked(){
            if !self.open||self.lane!=lane{self.lane=lane;self.draft=settings.lanes[lane];}
            self.open=true;
        }
    }
    pub fn draw(&mut self,ctx:&egui::Context,settings:&mut SpliceSettings)->bool{
        if !self.open{return false;}
        let mut open=self.open;let lane=self.lane;let d=&mut self.draft;let mut changed=false;
        egui::Window::new(format!("Live pitch splice · Lane {}",lane+1)).id(egui::Id::new("lane-splice"))
            .open(&mut open).default_width(440.0).show(ctx,|ui|{
            ui.small("H3000-inspired dual-delay pitch shifting. Stereo input, before lane pan and sends. No tempo change or sample-bank requirement.");
            ui.checkbox(&mut d.enabled,"Enable insert");
            ui.add_enabled_ui(d.enabled,|ui|{
                ui.add(egui::Slider::new(&mut d.pitch_ratio,0.125..=8.0).logarithmic(true).text("Pitch ratio"));
                ui.horizontal_wrapped(|ui|{
                    for (label,ratio) in [("− octave",0.5),("Unity",1.0),("+ fifth",1.5),("+ octave",2.0)]{
                        if ui.button(label).clicked(){d.pitch_ratio=ratio;}
                    }
                });
                ui.checkbox(&mut d.note_tracking,"Multiply by note pitch relative to C4");
                ui.small("Held note pitch continues through release; each delay head adopts pitch at its next splice boundary.");
                ui.add(egui::Slider::new(&mut d.cycle_ms,2.5..=60.0).text("Cycle ms"));
                ui.add(egui::Slider::new(&mut d.wet,0.0..=1.0).text("Wet mix"));
            });
            ui.small("Unity wet signal has one-frame latency. Enable/disable and cycle changes clear history; wet/pitch changes retain it. Dry is not latency compensated.");
            ui.horizontal_wrapped(|ui|{
                if ui.button("Reset draft").clicked(){*d=SpliceLane::default();}
                if ui.button("Revert").clicked(){*d=settings.lanes[lane];}
                if ui.add_enabled(*d!=settings.lanes[lane]&&d.runtime().is_valid(),egui::Button::new("Apply")).clicked(){
                    settings.lanes[lane]=*d;changed=true;
                }
            });
        });
        self.open=open;changed
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn default_bypass_and_saved_settings_roundtrip(){
        let mut s=SpliceSettings::default();assert!(s.is_default()&&!s.any_enabled());
        s.test_enabled(2);s.test_note_tracking(2);
        assert!(s.is_valid()&&s.any_enabled());
        let restored:SpliceSettings=serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(s,restored);
        s.lanes[2].cycle_ms=0.0;assert!(!s.is_valid());
    }
}
