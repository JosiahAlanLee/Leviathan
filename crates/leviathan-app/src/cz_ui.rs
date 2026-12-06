//! Explicit CZ tone editor and versioned project storage, with no DSP allocation.
use std::{io::Read, path::Path};
use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::{cz_env::{CzEnvSpec, CzLineSpec, CzTonePatch, CzPreset, cz_rate_to_hw, cz_level_to_hw},
    upd933::{Upd933IrqEnv, env_rate, env_target, DCO_TARGET_SHIFT, DCW_TARGET_SHIFT, DCA_TARGET_SHIFT},
    SynthRack};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "CzEnvSpec")]
struct EnvDef { rate: [u8;8], level: [u8;8], end: u8, sustain: i8 }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredEnv(#[serde(with="EnvDef")] CzEnvSpec);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredLine {
    env: [StoredEnv;3], wave:u8, second_wave:u8, window:u8, alternate:bool,
    dca_key:u8, dcw_key:u8,
}
impl From<CzLineSpec> for StoredLine {
    fn from(l:CzLineSpec)->Self {Self{env:l.env.map(StoredEnv),wave:l.wave,second_wave:l.second_wave,
        window:l.window,alternate:l.alternate,dca_key:l.dca_key,dcw_key:l.dcw_key}}
}
impl From<StoredLine> for CzLineSpec {
    fn from(l:StoredLine)->Self {Self{env:l.env.map(|e|e.0),wave:l.wave,second_wave:l.second_wave,
        window:l.window,alternate:l.alternate,dca_key:l.dca_key,dcw_key:l.dcw_key}}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredTone {
    line:[StoredLine;2], mode:u8, octave:i8, detune_sign:i8, detune_semi:u8,
    detune_fine:u8, mod_mode:u8, mute_other:bool, chip_pitch_mod:u8,
    vib_wave:u8, vib_delay:u8, vib_rate:u8, vib_depth:u8, raw_hw_codes:bool,
}
impl Default for StoredTone {
    fn default()->Self {CzTonePatch::default().into()}
}
impl From<CzTonePatch> for StoredTone {
    fn from(t:CzTonePatch)->Self {Self{line:t.line.map(StoredLine::from),mode:t.mode,octave:t.octave,
        detune_sign:t.detune_sign,detune_semi:t.detune_semi,detune_fine:t.detune_fine,
        mod_mode:t.mod_mode,mute_other:t.mute_other,chip_pitch_mod:t.chip_pitch_mod,
        vib_wave:t.vib_wave,vib_delay:t.vib_delay,vib_rate:t.vib_rate,vib_depth:t.vib_depth,
        raw_hw_codes:t.raw_hw_codes}}
}
impl StoredTone {
    pub fn tone(self)->CzTonePatch {CzTonePatch{line:self.line.map(CzLineSpec::from),mode:self.mode,
        octave:self.octave,detune_sign:self.detune_sign,detune_semi:self.detune_semi,
        detune_fine:self.detune_fine,mod_mode:self.mod_mode,mute_other:self.mute_other,
        chip_pitch_mod:self.chip_pitch_mod,vib_wave:self.vib_wave,vib_delay:self.vib_delay,
        vib_rate:self.vib_rate,vib_depth:self.vib_depth,raw_hw_codes:self.raw_hw_codes}}
}
pub fn valid(t:&CzTonePatch)->bool {
    let max=if t.raw_hw_codes {127}else{99};
    t.mode<=3 && (-1..=1).contains(&t.octave) && matches!(t.detune_sign,-1|1)
    && t.detune_semi<=47 && t.detune_fine<=60 && t.mod_mode<=2 && t.chip_pitch_mod<=3
    && t.vib_wave<=3 && t.vib_delay<=99 && t.vib_rate<=99 && t.vib_depth<=99
    && t.line.iter().all(|l| l.wave<=7 && l.second_wave<=7 && l.window<=7 && l.dca_key<=9
        && l.dcw_key<=9 && l.env.iter().all(|e| e.end<=7 && e.sustain>=-1
            && (e.sustain<0 || (e.sustain as u8)<e.end)
            && e.rate.iter().chain(e.level.iter()).all(|v|*v<=max)))
}
fn canonical(mut tone:CzTonePatch)->CzTonePatch {
    for line in &mut tone.line { for env in &mut line.env {
        env.end=env.end.min(7);
        env.level[env.end as usize]=0;
        if env.sustain>=env.end as i8 {env.sustain=-1;}
    }}
    tone
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CzSettings {
    version:u8,
    pub chip_lanes:u8,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    pub tones:[Option<StoredTone>;NUM_LANES],
    #[serde(default, skip_serializing_if = "extensions_default", deserialize_with = "leviathan_core::lane_serde::deserialize")]
    pub extensions:[crate::cz5000_ui::StoredLane;NUM_LANES],
}
fn extensions_default(lanes:&[crate::cz5000_ui::StoredLane;NUM_LANES])->bool {
    lanes.iter().all(|lane| *lane==crate::cz5000_ui::StoredLane::default())
}
impl Default for CzSettings {
    fn default()->Self {Self{version:1,chip_lanes:0,tones:[None;NUM_LANES],extensions:[Default::default();NUM_LANES]}}
}
impl CzSettings {
    pub fn is_default(&self)->bool {*self==Self::default()}
    pub fn is_valid(&self)->bool {
        self.version==1
        && self.tones.iter().flatten().all(|s|valid(&s.tone()))
        && self.extensions.iter().all(|settings| settings.is_valid())
    }
    pub fn apply(self,rack:&mut SynthRack) {
        if !self.is_valid(){return;}
        for (lane,tone) in self.tones.into_iter().enumerate() {
            rack.set_cz_lane_config(lane,self.chip_lanes & (1<<lane)!=0,tone.map(StoredTone::tone));
        }
    }
    pub fn apply_extensions(self,state:&dyn leviathan_dsp::cz_lane::Host) {
        if !self.is_valid(){return;}
        let mut state=state.borrow_mut();
        for (lane,config) in self.extensions.into_iter().enumerate() {
            state.set_config(lane,config.runtime());
        }
    }
}

#[derive(Clone, Copy)]
struct LaneEdit { enabled:bool, tone:Option<StoredTone>, extension:crate::cz5000_ui::StoredLane }
impl LaneEdit {
    fn read(s:&CzSettings,lane:usize)->Self {Self{enabled:s.chip_lanes&(1<<lane)!=0,tone:s.tones[lane],extension:s.extensions[lane]}}
    fn write(self,s:&mut CzSettings,lane:usize) {
        s.tones[lane]=self.tone;
        s.extensions[lane]=self.extension;
        if self.enabled {s.chip_lanes|=1<<lane;} else {s.chip_lanes&=!(1<<lane);}
    }
}
#[derive(Default)]
pub struct CzUi {
    open:bool, lane:usize, draft:Option<CzTonePatch>, enabled:bool,
    extension:crate::cz5000_ui::StoredLane,
    undo:Vec<LaneEdit>, redo:Vec<LaneEdit>, path:String, hex:String, status:String,
}
impl CzUi {
    pub fn reset(&mut self) {*self=Self::default();}
    fn begin(&mut self,lane:usize,settings:&CzSettings){
        self.open=true;self.lane=lane;self.undo.clear();self.redo.clear();
        self.status.clear();self.restore(LaneEdit::read(settings,lane));
    }
    fn restore(&mut self,e:LaneEdit){self.enabled=e.enabled;self.draft=e.tone.map(StoredTone::tone);self.extension=e.extension;}
    fn remember(stack:&mut Vec<LaneEdit>,e:LaneEdit){if stack.len()>=32{stack.remove(0);}stack.push(e);}
    pub fn button(&mut self,ui:&mut egui::Ui,lane:usize,settings:&CzSettings){
        if ui.button("CZ envelope editor…").clicked(){self.begin(lane,settings);}
    }
    pub fn draw(&mut self,ctx:&egui::Context,settings:&mut CzSettings)->bool {
        if !self.open{return false;}
        let mut open=self.open;let mut changed=false;
        egui::Window::new(format!("CZ · Lane {}",self.lane+1))
            .id(egui::Id::new("cz-envelope-editor")).open(&mut open).resizable(true)
            .default_width(700.0).show(ctx,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.checkbox(&mut self.enabled,"Integer uPD933");
                if ui.button("New explicit tone").clicked(){self.draft=Some(CzTonePatch::default());self.enabled=true;}
                if ui.button("Macro voice").clicked(){self.draft=None;}
                if ui.button("Revert draft").clicked(){self.restore(LaneEdit::read(settings,self.lane));}
                if ui.add_enabled(!self.undo.is_empty(),egui::Button::new("Undo applied")).clicked(){
                    if let Some(e)=self.undo.pop(){Self::remember(&mut self.redo,LaneEdit::read(settings,self.lane));e.write(settings,self.lane);self.restore(e);changed=true;}
                }
                if ui.add_enabled(!self.redo.is_empty(),egui::Button::new("Redo applied")).clicked(){
                    if let Some(e)=self.redo.pop(){Self::remember(&mut self.undo,LaneEdit::read(settings,self.lane));e.write(settings,self.lane);self.restore(e);changed=true;}
                }
            });
            ui.horizontal_wrapped(|ui|{
                egui::ComboBox::from_id_salt("cz-presets").selected_text("Factory-style examples").show_ui(ui,|ui|{
                    for (name,preset) in [("Brass ensemble",CzPreset::BrassEnsemble),("Resonance bell",CzPreset::ResoSweepBell),
                        ("Electric piano",CzPreset::ElectricPiano8Stage),("Bass pluck",CzPreset::SplitBassPluck),
                        ("Step sequence",CzPreset::StepArpWaveSeq),("Noise chime",CzPreset::CosmicNoiseChime)] {
                        if ui.button(name).clicked(){self.draft=Some(CzTonePatch::preset(preset));self.enabled=true;ui.close_menu();}
                    }
                });
                if ui.button("Apply CZ settings").clicked(){
                    let tone=self.draft.map(canonical);
                    if tone.as_ref().is_none_or(valid) && self.extension.is_valid(){
                        let next=LaneEdit{enabled:self.enabled,tone:tone.map(StoredTone::from),extension:self.extension};
                        let old=LaneEdit::read(settings,self.lane);
                        if old.enabled!=next.enabled||old.tone!=next.tone||old.extension!=next.extension{
                            Self::remember(&mut self.undo,old);self.redo.clear();next.write(settings,self.lane);self.restore(next);changed=true;
                            self.status="Applied CZ tone and extension settings.".into();
                        }
                    }else{self.status="Invalid CZ settings; not applied.".into();}
                }
            });
            let old=LaneEdit::read(settings,self.lane);
            if old.enabled!=self.enabled||old.tone!=self.draft.map(StoredTone::from)||old.extension!=self.extension{ui.label("Unapplied draft");}
            ui.label("Explicit envelopes are lane-wide. Enabled Tone Mix can blend step macros at the A/B depth; applying tone or mode changes can retrigger a held note.");
            egui::ScrollArea::vertical().max_height((ctx.screen_rect().height()*0.65).max(120.0)).show(ui,|ui|{
                ui.collapsing("CZ-5000 · Tone B and MN3209 chorus",|ui|{
                    crate::cz5000_ui::lane_editor(ui,&mut self.extension);
                    ui.small("These are staged with Tone A. Apply tone commits the complete lane configuration; Undo/Revert also include Tone B and chorus.");
                });
                if let Some(t)=&mut self.draft {tone_editor(ui,t);}
                ui.separator();
                ui.collapsing("SysEx import / export",|ui|{
                    ui.label("263/264-byte REQUEST 1 compatibility format. Raw codes retained; not an archival byte-for-byte dump.");
                    ui.text_edit_singleline(&mut self.path);
                    ui.horizontal_wrapped(|ui|{
                        if ui.button("Import .syx path").clicked(){
                            let result=read_sysex(Path::new(self.path.trim()));
                            self.import(result);
                        }
                        if ui.button("Export new .syx path").clicked(){
                            self.status=match self.draft.filter(valid){
                                Some(t)=>write_sysex(Path::new(self.path.trim()),&canonical(t)).map(|_|"Exported new file.".to_string()).unwrap_or_else(|e|e),
                                None=>"No valid explicit tone.".into(),
                            };
                        }
                    });
                    ui.label("Or paste hexadecimal SysEx (spaces/newlines allowed):");
                    ui.add(egui::TextEdit::multiline(&mut self.hex).desired_rows(3));
                    ui.horizontal_wrapped(|ui|{
                        if ui.button("Import hex").clicked(){let result=parse_hex(&self.hex);self.import(result);}
                        if ui.button("Copy SysEx hex").clicked(){
                            if let Some(t)=self.draft.filter(valid){
                                let hex=canonical(t).to_sysex_263(0).iter().map(|v|format!("{v:02X}")).collect::<Vec<_>>().join(" ");
                                ui.ctx().copy_text(hex);
                            }
                        }
                    });
                });
                ui.label(&self.status);
            });
        });
        self.open=open;changed
    }
    fn import(&mut self,result:Result<CzTonePatch,String>){
        match result {Ok(t) if valid(&canonical(t))=>{self.draft=Some(canonical(t));self.enabled=true;self.status="Imported raw hardware codes; Apply to hear.".into();},
            Ok(_)=>self.status="Invalid imported tone.".into(),Err(e)=>self.status=e}
    }
}
fn read_sysex(path:&Path)->Result<CzTonePatch,String>{
    let mut data=Vec::new();
    std::fs::File::open(path).map_err(|e|e.to_string())?.take(265).read_to_end(&mut data).map_err(|e|e.to_string())?;
    CzTonePatch::from_sysex(&data).map_err(|e|format!("{e:?}"))
}
fn write_sysex(path:&Path,t:&CzTonePatch)->Result<(),String>{
    use std::io::Write;
    let mut f=std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e|e.to_string())?;
    f.write_all(&t.to_sysex_263(0)).map_err(|e|e.to_string())
}
fn parse_hex(s:&str)->Result<CzTonePatch,String>{
    if s.len()>4096{return Err("SysEx hex too long.".into());}
    let bytes=s.bytes().filter(|b|!b.is_ascii_whitespace()).collect::<Vec<_>>();
    if bytes.len()%2!=0||bytes.len()>528{return Err("Invalid SysEx hex length.".into());}
    let digit=|b:u8| (b as char).to_digit(16).map(|n|n as u8).ok_or("Invalid hexadecimal digit.".to_string());
    let data=bytes.chunks_exact(2).map(|p|Ok((digit(p[0])?<<4)|digit(p[1])?)).collect::<Result<Vec<u8>,String>>()?;
    CzTonePatch::from_sysex(&data).map_err(|e|format!("{e:?}"))
}

pub(crate) fn tone_editor(ui:&mut egui::Ui,t:&mut CzTonePatch)->bool {
    let before=*t;
    ui.label(if t.raw_hw_codes{"Raw hardware codes 0–127 (imported)"}else{"Panel values 0–99 (provisional mapping)"});
    ui.horizontal_wrapped(|ui|{
        for (i,label) in ["Line 1","Line 2","1 + 1′","1 + 2′"].into_iter().enumerate(){ui.selectable_value(&mut t.mode,i as u8,label);}
        ui.label("Octave");ui.add(egui::DragValue::new(&mut t.octave).range(-1..=1));
        ui.label("Detune sign");ui.selectable_value(&mut t.detune_sign,-1,"−");ui.selectable_value(&mut t.detune_sign,1,"+");
        ui.label("Semitones");ui.add(egui::DragValue::new(&mut t.detune_semi).range(0..=47));
        ui.label("Fine");ui.add(egui::DragValue::new(&mut t.detune_fine).range(0..=60));
    });
    ui.horizontal_wrapped(|ui|{
        ui.label("Modulation");for (i,label) in ["Off","Ring","Noise"].into_iter().enumerate(){ui.selectable_value(&mut t.mod_mode,i as u8,label);}
        ui.checkbox(&mut t.mute_other,"Mute carrier");
        ui.label("Chip PM");ui.add(egui::DragValue::new(&mut t.chip_pitch_mod).range(0..=3));
    });
    ui.horizontal_wrapped(|ui|{
        ui.label("Vibrato");for (i,label) in ["Triangle","Saw up","Saw down","Square"].into_iter().enumerate(){ui.selectable_value(&mut t.vib_wave,i as u8,label);}
        for (label,value) in [("Delay",&mut t.vib_delay),("Rate",&mut t.vib_rate),("Depth",&mut t.vib_depth)]{
            ui.label(label);ui.add(egui::DragValue::new(value).range(0..=99));
        }
    });
    let raw=t.raw_hw_codes;
    for (line,l) in t.line.iter_mut().enumerate(){
        ui.separator();ui.heading(format!("Line {}",line+1));
        ui.horizontal_wrapped(|ui|{
            ui.label("Wave");ui.add(egui::DragValue::new(&mut l.wave).range(0..=7));
            ui.checkbox(&mut l.alternate,"Alternate");ui.label("Second wave");ui.add(egui::DragValue::new(&mut l.second_wave).range(0..=7));
            ui.label("Window");ui.add(egui::DragValue::new(&mut l.window).range(0..=7));
            ui.label("DCA key follow");ui.add(egui::DragValue::new(&mut l.dca_key).range(0..=9));
            ui.label("DCW key follow");ui.add(egui::DragValue::new(&mut l.dcw_key).range(0..=9));
        });
        for (i,(name,kind)) in [("DCO · Pitch",Upd933IrqEnv::Dco),("DCW · Phase distortion",Upd933IrqEnv::Dcw),("DCA · Amplitude",Upd933IrqEnv::Dca)].into_iter().enumerate(){
            ui.push_id((line,i),|ui|envelope(ui,&mut l.env[i],name,kind,raw));
        }
    }
    *t!=before
}
fn envelope(ui:&mut egui::Ui,e:&mut CzEnvSpec,name:&str,kind:Upd933IrqEnv,raw:bool){
    let max=if raw{127}else{99};
    ui.group(|ui|{
        ui.horizontal_wrapped(|ui|{
            ui.strong(name);ui.label("End stage");let mut end=e.end.min(7)+1;
            if ui.add(egui::DragValue::new(&mut end).range(1..=8)).changed(){e.end=end-1;}
            if e.sustain>=e.end as i8{e.sustain=-1;}
            egui::ComboBox::from_id_salt("sustain").selected_text(if e.sustain<0{"One-shot".into()}else{format!("Sustain {}",e.sustain+1)}).show_ui(ui,|ui|{
                ui.selectable_value(&mut e.sustain,-1,"One-shot");
                for i in 0..e.end{ui.selectable_value(&mut e.sustain,i as i8,format!("Stage {}",i+1));}
            });
        });
        e.level[e.end as usize]=0;
        let width=ui.available_width().max(100.0);
        let (rect,response)=ui.allocate_exact_size(egui::vec2(width,110.0),egui::Sense::click_and_drag());
        let plot=rect.shrink2(egui::vec2(12.0,12.0));
        let painter=ui.painter_at(rect);
        let point=|stage:usize,level:u8|egui::pos2(plot.left()+plot.width()*(stage+1) as f32/8.0,plot.bottom()-plot.height()*level as f32/max as f32);
        if let Some(p)=response.interact_pointer_pos().filter(|_|response.dragged()||response.clicked()){
            let idx=(((p.x-plot.left())/plot.width()*8.0).round() as i32-1).clamp(0,7) as usize;
            if idx<e.end as usize{e.level[idx]=(((plot.bottom()-p.y)/plot.height())*max as f32).round().clamp(0.0,max as f32) as u8;}
        }
        let mut prev=egui::pos2(plot.left(),plot.bottom());
        for i in 0..8{
            let p=point(i,e.level[i]);let active=i<=e.end as usize;
            let color=if active{ui.visuals().selection.stroke.color}else{ui.visuals().weak_text_color()};
            painter.line_segment([egui::pos2(p.x,plot.top()),egui::pos2(p.x,plot.bottom())],egui::Stroke::new(0.5_f32,ui.visuals().weak_text_color()));
            painter.line_segment([prev,p],egui::Stroke::new(if active{2.0_f32}else{1.0_f32},color));
            painter.circle_filled(p,4.0,color);prev=p;
            if e.sustain==i as i8 || e.end==i as u8{
                painter.text(egui::pos2(p.x,rect.top()+1.0),egui::Align2::CENTER_TOP,if e.end==i as u8{"E"}else{"S"},egui::FontId::monospace(11.0),color);
            }
        }
        ui.small("Graph: equal-width stage positions; drag levels. Rate controls determine duration.");
        let shift=match kind{Upd933IrqEnv::Dco=>DCO_TARGET_SHIFT,Upd933IrqEnv::Dcw=>DCW_TARGET_SHIFT,Upd933IrqEnv::Dca=>DCA_TARGET_SHIFT};
        let mut previous=0;
        egui::ScrollArea::horizontal().id_salt("stages").show(ui,|ui|{
            egui::Grid::new("stage-grid").show(ui,|ui|{
                ui.label("Stage");ui.label("Rate");ui.label("Level");ui.label("Approx. ms");ui.end_row();
                for i in 0..8{
                    let active=i<=e.end as usize;
                    ui.label(format!("{}{}",i+1,if e.end==i as u8{" E"}else if e.sustain==i as i8{" S"}else{""}));
                    ui.add_enabled(active,egui::DragValue::new(&mut e.rate[i]).range(0..=max));
                    ui.add_enabled(i<e.end as usize,egui::DragValue::new(&mut e.level[i]).range(0..=max));
                    let level=if raw{e.level[i]}else{cz_level_to_hw(kind,e.level[i])};
                    let rate=if raw{e.rate[i]}else{cz_rate_to_hw(kind,e.rate[i])};
                    let target=env_target(u16::from(level),shift,kind==Upd933IrqEnv::Dco);
                    let delta=target.abs_diff(previous);
                    let ms=(delta.div_ceil(env_rate(rate)).max(1) as f64)/40.0;
                    ui.label(if active{format!("{ms:.2}")}else{"—".into()});ui.end_row();previous=target;
                }
            });
        });
        ui.small("Timing from native rate/level codes, excluding velocity and key follow; sustain wait not included.");
    });
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn settings_roundtrip_and_validation(){
        let mut s=CzSettings::default();assert!(s.is_default());s.chip_lanes=1;
        let mut t=CzTonePatch::preset(CzPreset::StepArpWaveSeq);t.raw_hw_codes=true;t.line[0].env[2].rate[0]=126;
        s.tones[0]=Some(t.into());assert!(s.is_valid());
        let restored:CzSettings=serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();assert_eq!(s,restored);
        let mut bad=t;bad.line[0].env[2].end=8;s.tones[0]=Some(bad.into());assert!(!s.is_valid());
    }
    #[test]
    fn old_cz_settings_keep_native_choice_and_default_extensions() {
        let mut original = CzSettings::default();
        original.chip_lanes = 0b00000101;
        original.tones[2] = Some(CzTonePatch::preset(CzPreset::StepArpWaveSeq).into());
        let encoded = serde_json::to_value(original).unwrap();
        assert!(encoded.get("extensions").is_none());
        let restored: CzSettings = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(restored, original);
        assert_eq!(serde_json::to_value(restored).unwrap(), encoded);
        let legacy_six = serde_json::json!({
            "version": 1, "chip_lanes": 1, "tones": [null, null, null, null, null, null]
        });
        let restored: CzSettings = serde_json::from_value(legacy_six).unwrap();
        assert_eq!(restored.chip_lanes, 1);
        assert!(restored.tones.iter().all(Option::is_none));
        assert!(extensions_default(&restored.extensions));
    }

    #[test]
    fn cz_extensions_preserve_complete_tone_b_without_forcing_native_a() {
        let mut settings = CzSettings::default();
        let mut tone_b = CzTonePatch::preset(CzPreset::ElectricPiano8Stage);
        tone_b.line[1].env[0].rate[6] = 93;
        settings.extensions[0] = crate::cz5000_ui::StoredLane {
            enabled: true, tone_mix: true, macro_depth: 0.625, tone_b: Some(tone_b.into()),
            tone_b_detune_cents: -12.5, tone_b_mix: 0.375,
            chorus: crate::cz5000_ui::StoredChorus(
                leviathan_dsp::mn3209_chorus::ChorusPreset::WarmStringEnsemble.params(),
            ),
        };
        let restored: CzSettings = serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(restored, settings);
        assert_eq!(restored.chip_lanes, 0);
        assert!(restored.tones.iter().all(Option::is_none));
        assert!(restored.is_valid());
        settings.extensions[0].tone_b_mix = 1.01;
        assert!(!settings.is_valid());
        settings.extensions[0].tone_b_mix = 0.5;
        settings.extensions[0].chorus.0.rate_hz = f32::NAN;
        assert!(!settings.is_valid());
    }

    #[test]fn hex_import_raw_and_bounds(){
        let t=CzTonePatch::preset(CzPreset::BrassEnsemble);
        let s=t.to_sysex_263(0).iter().map(|v|format!("{v:02x}")).collect::<Vec<_>>().join(" ");
        assert!(parse_hex(&s).unwrap().raw_hw_codes);assert!(parse_hex("xyz").is_err());
    }
}
