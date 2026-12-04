//! Native OPM register patch editor. Edits are committed as bounded lane snapshots.
use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::{ym2151::{OpmChannelPatch, OpmOperatorPatch}, SynthRack};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "OpmOperatorPatch")]
struct OpDef {
    dt1:u8, mul:u8, tl:u8, ks:u8, ar:u8, am_enable:bool,
    d1r:u8, dt2:u8, d2r:u8, d1l:u8, rr:u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredOp(#[serde(with="OpDef")] OpmOperatorPatch);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPatch {
    alg:u8, fb:u8, pms:u8, ams:u8, lfo_freq:u8, amd:u8, pmd:u8,
    lfo_wave:u8, noise_enable:bool, noise_freq:u8, ops:[StoredOp;4],
}
impl From<OpmChannelPatch> for StoredPatch {
    fn from(p:OpmChannelPatch)->Self {Self{alg:p.alg,fb:p.fb,pms:p.pms,ams:p.ams,lfo_freq:p.lfo_freq,
        amd:p.amd,pmd:p.pmd,lfo_wave:p.lfo_wave,noise_enable:p.noise_enable,noise_freq:p.noise_freq,
        ops:p.ops.map(StoredOp)}}
}
impl StoredPatch {
    pub fn patch(self)->OpmChannelPatch {OpmChannelPatch{alg:self.alg,fb:self.fb,pms:self.pms,ams:self.ams,
        lfo_freq:self.lfo_freq,amd:self.amd,pmd:self.pmd,lfo_wave:self.lfo_wave,noise_enable:self.noise_enable,
        noise_freq:self.noise_freq,ops:self.ops.map(|op|op.0)}}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpmSettings {
    version:u8,
    pub legacy_lanes:u8,
    pub patches:[Option<StoredPatch>;NUM_LANES],
}
impl Default for OpmSettings {
    fn default()->Self{Self{version:1,legacy_lanes:0,patches:[None;NUM_LANES]}}
}
impl OpmSettings {
    pub fn is_default(&self)->bool{*self==Self::default()}
    pub fn is_valid(&self)->bool{self.version==1 && u16::from(self.legacy_lanes)&!((1u16<<NUM_LANES)-1)==0
        && self.patches.iter().flatten().all(|p|p.patch().is_valid())}
    pub fn legacy(&self,lane:usize)->bool{self.legacy_lanes&(1<<lane)!=0}
    pub fn patch(&self,lane:usize)->OpmChannelPatch{self.patches[lane].map(StoredPatch::patch).unwrap_or_default()}
    pub fn apply(self,rack:&mut SynthRack){for lane in 0..NUM_LANES{rack.set_fm_lane_config(lane,self.legacy(lane),self.patch(lane));}}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Edit {legacy:bool, patch:OpmChannelPatch}
impl Edit {
    fn read(s:&OpmSettings,lane:usize)->Self{Self{legacy:s.legacy(lane),patch:s.patch(lane)}}
    fn write(self,s:&mut OpmSettings,lane:usize){
        if self.legacy{s.legacy_lanes|=1<<lane;}else{s.legacy_lanes&=!(1<<lane);}
        s.patches[lane]=(self.patch!=OpmChannelPatch::default()).then_some(self.patch.into());
    }
}
#[derive(Default)]
pub struct OpmUi {
    open:bool,lane:usize,draft:Option<Edit>,undo:Vec<Edit>,redo:Vec<Edit>,
}
impl OpmUi {
    pub fn reset(&mut self){*self=Self::default();}
    pub fn button(&mut self,ui:&mut egui::Ui,lane:usize,settings:&OpmSettings){
        if ui.button("OPM register editor…").clicked(){
            if !self.open || self.lane!=lane { self.lane=lane;self.draft=Some(Edit::read(settings,lane));self.undo.clear();self.redo.clear(); }
            self.open=true;
        }
    }
    fn push(stack:&mut Vec<Edit>,edit:Edit){if stack.len()>=32{stack.remove(0);}stack.push(edit);}
    pub fn draw(&mut self,ctx:&egui::Context,settings:&mut OpmSettings)->bool{
        if !self.open{return false;}
        let mut open=self.open;let mut changed=false;
        let lane=self.lane;
        let mut edit=self.draft.unwrap_or_else(||Edit::read(settings,lane));
        egui::Window::new(format!("FM4 / Yamaha OPM · Lane {}",lane+1))
            .id(egui::Id::new("native-opm-editor")).open(&mut open).resizable(true)
            .default_width(620.0).show(ctx,|ui|{
            ui.label("Native 3.579545 MHz OPM · 4 operators · YM3012 conversion · rack mixer pan");
            ui.checkbox(&mut edit.legacy,"Legacy FM4 (historical projects only)");
            ui.horizontal_wrapped(|ui|{
                if ui.button("Starting tone").clicked(){edit=Edit{legacy:false,patch:OpmChannelPatch::default()};}
                if ui.button("Revert draft").clicked(){edit=Edit::read(settings,lane);}
                if ui.add_enabled(!self.undo.is_empty(),egui::Button::new("Undo applied")).clicked(){
                    if let Some(old)=self.undo.pop(){Self::push(&mut self.redo,Edit::read(settings,lane));old.write(settings,lane);edit=old;changed=true;}
                }
                if ui.add_enabled(!self.redo.is_empty(),egui::Button::new("Redo applied")).clicked(){
                    if let Some(next)=self.redo.pop(){Self::push(&mut self.undo,Edit::read(settings,lane));next.write(settings,lane);edit=next;changed=true;}
                }
                let old=Edit::read(settings,lane);
                if ui.add_enabled(edit!=old && edit.patch.is_valid(),egui::Button::new("Apply")).clicked(){
                    Self::push(&mut self.undo,old);self.redo.clear();edit.write(settings,lane);changed=true;
                }
            });
            if edit!=Edit::read(settings,lane){ui.label("Unapplied draft");}
            ui.small("Apply restarts this lane's held FM note. Register settings are lane-wide; old macro locks are retained but inactive in native mode.");
            egui::ScrollArea::vertical().max_height((ctx.screen_rect().height()*0.68).max(120.0)).show(ui,|ui|{
                ui.add_enabled_ui(!edit.legacy,|ui|patch_editor(ui,&mut edit.patch));
                if edit.legacy{ui.label("Legacy macro controls are available in the Voice deck.");}
            });
        });
        self.draft=Some(edit);self.open=open;changed
    }
}
const ALGORITHMS:[&str;8]=[
    "M1 → C1 → M2 → C2", "(M1 + C1) → M2 → C2",
    "(M1 + (C1 → M2)) → C2", "((M1 → C1) + M2) → C2",
    "(M1 → C1) + (M2 → C2)", "M1 → C1, M2, C2 (three carriers)",
    "(M1 → C1) + M2 + C2", "M1 + C1 + M2 + C2",
];
fn value(ui:&mut egui::Ui,label:&str,v:&mut u8,max:u8){
    ui.label(label);ui.add(egui::DragValue::new(v).range(0..=max));
}
fn patch_editor(ui:&mut egui::Ui,p:&mut OpmChannelPatch){
    ui.heading("Algorithm and feedback");
    egui::ComboBox::from_id_salt("opm-algorithm").selected_text(format!("{}: {}",p.alg,ALGORITHMS[p.alg.min(7) as usize])).show_ui(ui,|ui|{
        for (i,label) in ALGORITHMS.iter().enumerate(){ui.selectable_value(&mut p.alg,i as u8,format!("{i}: {label}"));}
    });
    ui.horizontal_wrapped(|ui|{value(ui,"Feedback (M1)",&mut p.fb,7);});
    ui.heading("Operators · native register values");
    ui.small("MUL 0 = 0.5×; TL 0 = loudest; envelope rates increase in speed with value. D1L is attenuation.");
    egui::ScrollArea::horizontal().id_salt("opm-operator-grid-scroll").show(ui,|ui|{
        egui::Grid::new("opm-operator-grid").striped(true).show(ui,|ui|{
            ui.label("Register");
            for name in ["M1 / O1","C1 / O2","M2 / O3","C2 / O4"]{ui.strong(name);}
            ui.end_row();
            for (label,max,field) in [
                ("MUL",15,0),("DT1",7,1),("DT2",3,2),("TL",127,3),
                ("KS",3,4),("AR",31,5),("D1R",31,6),("D1L",15,7),("D2R",31,8),("RR",15,9)
            ]{
                ui.label(label);
                for op in &mut p.ops{
                    let v=match field{0=>&mut op.mul,1=>&mut op.dt1,2=>&mut op.dt2,3=>&mut op.tl,
                        4=>&mut op.ks,5=>&mut op.ar,6=>&mut op.d1r,7=>&mut op.d1l,8=>&mut op.d2r,_=>&mut op.rr};
                    ui.add(egui::DragValue::new(v).range(0..=max));
                }
                ui.end_row();
            }
            ui.label("AM enable");for op in &mut p.ops{ui.checkbox(&mut op.am_enable,"");}ui.end_row();
        });
    });
    ui.heading("LFO / noise");
    ui.horizontal_wrapped(|ui|{
        value(ui,"Frequency",&mut p.lfo_freq,255);value(ui,"AMD",&mut p.amd,127);
        value(ui,"PMD",&mut p.pmd,127);value(ui,"AMS",&mut p.ams,3);value(ui,"PMS",&mut p.pms,7);
    });
    ui.horizontal_wrapped(|ui|{
        for (i,name) in ["Saw","Square","Triangle","Random"].iter().enumerate(){ui.selectable_value(&mut p.lfo_wave,i as u8,*name);}
    });
    ui.horizontal_wrapped(|ui|{
        ui.checkbox(&mut p.noise_enable,"C2 noise (channel 7 behavior)");
        value(ui,"Noise frequency",&mut p.noise_freq,31);
    });
    ui.small("Each tracker lane is an independent mono OPM channel. Native chip panning is available on the standalone stereo core; the lane mixer handles pan here.");
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]fn native_default_and_register_settings_roundtrip(){
        let mut s=OpmSettings::default();assert!(s.is_default());assert!(!s.legacy(0));
        let mut p=OpmChannelPatch::default();p.alg=7;p.ops[2].d1r=31;p.ops[3].dt2=3;
        s.patches[1]=Some(p.into());s.legacy_lanes=1;assert!(s.is_valid());
        let restored:OpmSettings=serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(restored,s);assert_eq!(restored.patch(1),p);assert!(restored.legacy(0));
        p.ops[2].d1r=32;s.patches[1]=Some(p.into());assert!(!s.is_valid());
    }
}
