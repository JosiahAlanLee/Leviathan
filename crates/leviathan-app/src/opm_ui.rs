//! Native OPM register patch editor. Edits are committed as bounded lane snapshots.
use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::{ym2151::{OpmChannelPatch, OpmOperatorPatch}, ym2414::{OpzChannelPatch,OpzOperatorPatch,Tx81zCleanPreset}, SynthRack};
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
#[serde(remote = "OpzOperatorPatch")]
struct OpzOpDef {
    dt1:u8,mul:u8,fine:u8,waveform:u8,fix_mode:bool,fix_range:u8,fix_freq:u8,
    tl:u8,ks:u8,ar:u8,am_enable:bool,d1r:u8,dt2:u8,d2r:u8,eg_shift:u8,reverb_rate:u8,d1l:u8,rr:u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredOpzOp(#[serde(with="OpzOpDef")] OpzOperatorPatch);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredOpz {
    alg:u8, fb:u8, pan_left:bool, pan_right:bool, pms:u8, ams:u8, lfo_freq:u8, amd:u8, pmd:u8, lfo_wave:u8, lfo_sync:bool, pms2:u8, ams2:u8, lfo2_freq:u8, amd2:u8, pmd2:u8, lfo2_wave:u8, lfo2_sync:bool, noise_enable:bool, noise_freq:u8, ops:[StoredOpzOp;4],
}
impl From<OpzChannelPatch> for StoredOpz{
    fn from(p:OpzChannelPatch)->Self{Self{alg:p.alg,fb:p.fb,pan_left:p.pan_left,pan_right:p.pan_right,pms:p.pms,ams:p.ams,lfo_freq:p.lfo_freq,amd:p.amd,pmd:p.pmd,lfo_wave:p.lfo_wave,lfo_sync:p.lfo_sync,pms2:p.pms2,ams2:p.ams2,lfo2_freq:p.lfo2_freq,amd2:p.amd2,pmd2:p.pmd2,lfo2_wave:p.lfo2_wave,lfo2_sync:p.lfo2_sync,noise_enable:p.noise_enable,noise_freq:p.noise_freq,ops:p.ops.map(StoredOpzOp)}}
}
impl StoredOpz{
    pub fn patch(self)->OpzChannelPatch{OpzChannelPatch{alg:self.alg,fb:self.fb,pan_left:self.pan_left,pan_right:self.pan_right,pms:self.pms,ams:self.ams,lfo_freq:self.lfo_freq,amd:self.amd,pmd:self.pmd,lfo_wave:self.lfo_wave,lfo_sync:self.lfo_sync,pms2:self.pms2,ams2:self.ams2,lfo2_freq:self.lfo2_freq,amd2:self.amd2,pmd2:self.pmd2,lfo2_wave:self.lfo2_wave,lfo2_sync:self.lfo2_sync,noise_enable:self.noise_enable,noise_freq:self.noise_freq,ops:self.ops.map(|o|o.0)}}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpmSettings {
    version:u8,
    pub legacy_lanes:u8,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    pub patches:[Option<StoredPatch>;NUM_LANES],
    #[serde(default)]
    pub opz_lanes:u8,
    #[serde(default, deserialize_with = "leviathan_core::lane_serde::deserialize")]
    pub opz_patches:[Option<StoredOpz>;NUM_LANES],
}
impl Default for OpmSettings {
    fn default()->Self{Self{version:1,legacy_lanes:0,patches:[None;NUM_LANES],opz_lanes:0,opz_patches:[None;NUM_LANES]}}
}
impl OpmSettings {
    pub fn is_default(&self)->bool{*self==Self::default()}
    pub fn is_valid(&self)->bool{self.version==1 && self.legacy_lanes&self.opz_lanes==0
        && self.patches.iter().flatten().all(|p|p.patch().is_valid())
        && self.opz_patches.iter().flatten().all(|p|p.patch().is_valid())}
    pub fn legacy(&self,lane:usize)->bool{self.legacy_lanes&(1<<lane)!=0}
    pub fn patch(&self,lane:usize)->OpmChannelPatch{self.patches[lane].map(StoredPatch::patch).unwrap_or_default()}
    pub fn opz(&self,lane:usize)->bool{self.opz_lanes&(1<<lane)!=0}
    pub fn opz_patch(&self,lane:usize)->OpzChannelPatch{self.opz_patches[lane].map(StoredOpz::patch).unwrap_or_default()}
    pub fn apply(self,rack:&mut SynthRack){for lane in 0..NUM_LANES{rack.set_fm_backends(lane,self.legacy(lane),self.opz(lane),self.patch(lane),self.opz_patch(lane));}}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Edit {legacy:bool, opz:bool, patch:OpmChannelPatch, opz_patch:OpzChannelPatch}
impl Edit {
    fn read(s:&OpmSettings,lane:usize)->Self{Self{legacy:s.legacy(lane),opz:s.opz(lane),patch:s.patch(lane),opz_patch:s.opz_patch(lane)}}
    fn write(self,s:&mut OpmSettings,lane:usize){
        if self.legacy{s.legacy_lanes|=1<<lane;}else{s.legacy_lanes&=!(1<<lane);}
        s.patches[lane]=(self.patch!=OpmChannelPatch::default()).then_some(self.patch.into());
        if self.opz{s.opz_lanes|=1<<lane;}else{s.opz_lanes&=!(1<<lane);}
        s.opz_patches[lane]=(self.opz_patch!=OpzChannelPatch::default()).then_some(self.opz_patch.into());
    }
}
#[derive(Default)]
pub struct OpmUi {
    open:bool,lane:usize,draft:Option<Edit>,undo:Vec<Edit>,redo:Vec<Edit>,
}
impl OpmUi {
    pub fn reset(&mut self){*self=Self::default();}
    pub fn button(&mut self,ui:&mut egui::Ui,lane:usize,settings:&OpmSettings){
        let label=if settings.opz(lane){"OPZ / TX81Z register editor…"}else{"OPM register editor…"};
        if ui.button(label).clicked(){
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
        egui::Window::new(format!("FM4 register editor · Lane {}",lane+1))
            .id(egui::Id::new("native-opm-editor")).open(&mut open).resizable(true)
            .default_width(620.0).show(ctx,|ui|{
            ui.label("FM backend · explicit lane selection");
            ui.horizontal_wrapped(|ui|{
                if ui.selectable_label(!edit.legacy&&!edit.opz,"OPM / YM2151").clicked(){edit.legacy=false;edit.opz=false;}
                if ui.selectable_label(edit.opz,"OPZ / TX81Z").clicked(){edit.legacy=false;edit.opz=true;}
                if ui.selectable_label(edit.legacy,"Legacy FM4").clicked(){edit.legacy=true;edit.opz=false;}
            });
            ui.small("Native clock and YM3012 conversion; both register patches remain saved when switching backends.");
            ui.horizontal_wrapped(|ui|{
                if ui.button("Starting tone").clicked(){if edit.opz{edit.opz_patch=OpzChannelPatch::default();}else{edit.legacy=false;edit.patch=OpmChannelPatch::default();}}
                if ui.button("Revert draft").clicked(){edit=Edit::read(settings,lane);}
                if ui.add_enabled(!self.undo.is_empty(),egui::Button::new("Undo applied")).clicked(){
                    if let Some(old)=self.undo.pop(){Self::push(&mut self.redo,Edit::read(settings,lane));old.write(settings,lane);edit=old;changed=true;}
                }
                if ui.add_enabled(!self.redo.is_empty(),egui::Button::new("Redo applied")).clicked(){
                    if let Some(next)=self.redo.pop(){Self::push(&mut self.undo,Edit::read(settings,lane));next.write(settings,lane);edit=next;changed=true;}
                }
                let old=Edit::read(settings,lane);
                if ui.add_enabled(edit!=old && edit.patch.is_valid() && edit.opz_patch.is_valid() && !(edit.legacy&&edit.opz),egui::Button::new("Apply")).clicked(){
                    Self::push(&mut self.undo,old);self.redo.clear();edit.write(settings,lane);changed=true;
                }
            });
            if edit!=Edit::read(settings,lane){ui.label("Unapplied draft");}
            ui.small("Apply restarts this lane's held FM note. Register settings are lane-wide; the FM4 macro knobs and locks bend this patch, and leave it as it is at their defaults.");
            egui::ScrollArea::vertical().max_height((ctx.screen_rect().height()*0.68).max(120.0)).show(ui,|ui|{
                if edit.opz{opz_editor(ui,&mut edit.opz_patch);}else if edit.legacy{ui.label("Legacy macro controls are available in the Voice deck.");}else{patch_editor(ui,&mut edit.patch);}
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
fn opz_editor(ui:&mut egui::Ui,p:&mut OpzChannelPatch){
    ui.heading("TX81Z / OPZ tone");
    ui.small("Original authored presets, not Yamaha factory voices. Native raw register values; waveform 0–7 corresponds to W1–W8.");
    ui.horizontal_wrapped(|ui|{
        for (i,name) in ["SubWave5Bass","Darkside Reese","Hollow Garage Sub","Metallic Reverb Bell","Rave Chord Stab","Fixed Knock Sub","Formant Wave8 Lead","Cyber FM Perc"].iter().enumerate(){
            if ui.button(*name).clicked(){*p=Tx81zCleanPreset::from_index(i).patch();}
        }
    });
    egui::ComboBox::from_id_salt("opz-algorithm").selected_text(format!("{}: {}",p.alg+1,ALGORITHMS[p.alg.min(7) as usize])).show_ui(ui,|ui|{
        for (i,label) in ALGORITHMS.iter().enumerate(){ui.selectable_value(&mut p.alg,i as u8,format!("{}: {label}",i+1));}
    });
    ui.horizontal_wrapped(|ui|value(ui,"Feedback",&mut p.fb,7));
    ui.heading("Operators");
    ui.small("Synthesis order O1–O4; fixed mode uses fixed coarse/range and fine instead of MUL/DT1. O1 has no EG shift in this model.");
    egui::ScrollArea::horizontal().id_salt("opz-grid-scroll").show(ui,|ui|{
        egui::Grid::new("opz-operator-grid").striped(true).show(ui,|ui|{
            ui.label("Register");for name in ["O1 / feedback","O2","O3","O4 / carrier"]{ui.strong(name);}ui.end_row();
            ui.label("Fixed mode");for o in &mut p.ops{ui.checkbox(&mut o.fix_mode,"");}ui.end_row();
            for (label,max,field) in [("Waveform (0=W1)",7,0),("MUL",15,1),("Fine",15,2),("DT1",7,3),("DT2",3,4),("Fixed range",7,5),("Fixed coarse",15,6),("TL",127,7),("KS",3,8),("AR",31,9),("D1R",31,10),("D1L",15,11),("D2R",31,12),("RR",15,13),("EG shift",3,14),("Pseudo-reverb",7,15)]{
                ui.label(label);
                for (i,o) in p.ops.iter_mut().enumerate(){
                    let enabled=match field{1|3=>!o.fix_mode,5|6=>o.fix_mode,14=>i!=0,_=>true};
                    let v=match field{0=>&mut o.waveform,1=>&mut o.mul,2=>&mut o.fine,3=>&mut o.dt1,4=>&mut o.dt2,5=>&mut o.fix_range,6=>&mut o.fix_freq,7=>&mut o.tl,8=>&mut o.ks,9=>&mut o.ar,10=>&mut o.d1r,11=>&mut o.d1l,12=>&mut o.d2r,13=>&mut o.rr,14=>&mut o.eg_shift,15=>&mut o.reverb_rate,_=>unreachable!()};
                    ui.add_enabled(enabled,egui::DragValue::new(v).range(0..=max));
                }
                ui.end_row();
            }
            ui.label("AM enable");for o in &mut p.ops{ui.checkbox(&mut o.am_enable,"");}ui.end_row();
            ui.label("Nominal fixed Hz");
            for o in &p.ops{
                if o.fix_mode{let coarse=if o.fix_freq==0{8}else{u32::from(o.fix_freq)<<4};ui.label(((coarse|u32::from(o.fine))<<o.fix_range).to_string());}else{ui.label("—");}
            }
            ui.end_row();
        });
    });
    for which in 0..2{
        ui.push_id(which,|ui|{
            ui.heading(format!("LFO {}",which+1));
            let (freq,amd,pmd,ams,pms,wave,sync)=if which==0{(&mut p.lfo_freq,&mut p.amd,&mut p.pmd,&mut p.ams,&mut p.pms,&mut p.lfo_wave,&mut p.lfo_sync)}
                else{(&mut p.lfo2_freq,&mut p.amd2,&mut p.pmd2,&mut p.ams2,&mut p.pms2,&mut p.lfo2_wave,&mut p.lfo2_sync)};
            ui.horizontal_wrapped(|ui|{
                value(ui,"Frequency",freq,255);value(ui,"AMD",amd,127);value(ui,"PMD",pmd,127);value(ui,"AMS",ams,3);value(ui,"PMS",pms,7);
            });
            ui.horizontal_wrapped(|ui|{
                for (i,name) in ["Saw","Square","Triangle","Random"].iter().enumerate(){ui.selectable_value(wave,i as u8,*name);}
                ui.checkbox(sync,"Key sync");
            });
        });
    }
    ui.horizontal_wrapped(|ui|{ui.checkbox(&mut p.noise_enable,"O4 noise (virtual channel 7)");value(ui,"Noise frequency",&mut p.noise_freq,31);});
    ui.small("Independent mono tracker channel. Raw chip output-routing flags are retained in the patch, but the lane mixer owns pan. Nominal fixed-frequency arithmetic is corrected; physical TX81Z parity is not established.");
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]fn opz_is_additive_and_rejects_conflicting_backend_flags(){
        let old=r#"{"version":1,"legacy_lanes":0,"patches":[null,null,null,null,null,null]}"#;
        let mut s:OpmSettings=serde_json::from_str(old).unwrap();
        assert!(s.is_default());
        let mut p=Tx81zCleanPreset::FixedKnockSub.patch();
        s.opz_lanes=2;s.opz_patches[1]=Some(p.into());
        assert!(s.is_valid());
        let restored:OpmSettings=serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(restored,s);assert_eq!(restored.opz_patch(1),p);
        s.legacy_lanes=2;assert!(!s.is_valid());s.legacy_lanes=0;
        p.ops[0].fine=16;s.opz_patches[1]=Some(p.into());assert!(!s.is_valid());
    }
    #[test]fn native_default_and_register_settings_roundtrip(){
        let mut s=OpmSettings::default();assert!(s.is_default());assert!(!s.legacy(0));
        let mut p=OpmChannelPatch::default();p.alg=7;p.ops[2].d1r=31;p.ops[3].dt2=3;
        s.patches[1]=Some(p.into());s.legacy_lanes=1;assert!(s.is_valid());
        let restored:OpmSettings=serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(restored,s);assert_eq!(restored.patch(1),p);assert!(restored.legacy(0));
        p.ops[2].d1r=32;s.patches[1]=Some(p.into());assert!(!s.is_valid());
    }
}
