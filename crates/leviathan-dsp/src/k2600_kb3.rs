// SPDX-License-Identifier: BSD-3-Clause
//! Standalone K2600 KB3 foundation. Program data, event state, and a
//! free-running sine tonewheel bank. No rack or VAST allocator dependency.
//! See docs/K2600_KB3.md for documented behavior and approximation limits.
use crate::k2000::{db_to_linear, exp2_fast, midi_key_to_hz};

pub const MAX_WHEELS: usize = 95;
pub const DRAWBARS: usize = 9;
pub const VOICE_BUDGET: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kb3Error { InvalidNote, InvalidVelocity, InvalidWheelCount, InvalidProgram, InvalidController }

/// Include the keyclick oscillator, round up to a whole sample voice.
pub const fn reserved_voices(wheels: u8) -> Result<usize, Kb3Error> {
    if wheels < 24 || wheels > 95 { Err(Kb3Error::InvalidWheelCount) }
    else { Ok((wheels as usize + 2) / 2) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScannerMode {
    Vib1, Vib2, Vib3, Chor1, Chor2, #[default] Chor3,
}
impl ScannerMode {
    pub const fn cc93(self) -> u8 {
        match self { Self::Vib1=>0, Self::Vib2=>36, Self::Vib3=>58,
            Self::Chor1=>79, Self::Chor2=>100, Self::Chor3=>122 }
    }
    /// Exact documented preset values. Nearest anchor for intermediate CC
    /// values is a software policy; ties select the lower anchor.
    pub fn from_cc93(v: u8) -> Self {
        let mut best = Self::Vib1;
        let mut distance = u8::MAX;
        for mode in [Self::Vib1,Self::Vib2,Self::Vib3,Self::Chor1,Self::Chor2,Self::Chor3] {
            let d = v.abs_diff(mode.cc93());
            if d < distance { best = mode; distance = d; }
        }
        best
    }
}

/// Convert 7-bit ribbon position with exact -127/0/+127 endpoints.
/// Widen before multiplication; do not wrap at CC=0.
pub const fn bipolar_cc(v: u8) -> i8 {
    let v = (if v > 127 {127} else {v}) as i16;
    if v < 64 { ((v-64)*127/64) as i8 } else { ((v-64)*127/63) as i8 }
}

/// Live controls, separate from patch data; the same CC assignments can
/// drive a desktop editor, tracker automation or Android.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kb3Controls {
    pub drawbars: [u8; DRAWBARS],
    pub expression: u8,
    pub volume: u8,
    pub percussion: bool,
    pub percussion_high: bool,
    pub percussion_loud: bool,
    pub percussion_fast: bool,
    pub rotor_fast: bool,
    pub scanner_on: bool,
    pub scanner: ScannerMode,
    pub keyclick: u8,
    pub leakage: u8,
    pub sustain: bool,
    pub sostenuto: bool,
}
impl Default for Kb3Controls {
    fn default() -> Self {
        Self { drawbars: [127,127,127,0,0,0,0,0,0], expression:127,
            volume:127, percussion:true, percussion_high:false,
            percussion_loud:false, percussion_fast:true, rotor_fast:false,
            scanner_on:false, scanner:ScannerMode::Chor3, keyclick:32,
            leakage:0, sustain:false, sostenuto:false }
    }
}
impl Kb3Controls {
    pub fn apply_cc(&mut self, cc: u8, value: u8) -> Result<bool, Kb3Error> {
        if cc > 127 || value > 127 { return Err(Kb3Error::InvalidController); }
        let on = value >= 64;
        match cc {
            6 | 12 => self.drawbars[0] = value,
            22..=28 => self.drawbars[(cc-21) as usize] = value,
            13..=19 => self.drawbars[(cc-12) as usize] = value,
            1 | 20 => self.drawbars[8] = value,
            4 | 8 => self.expression = value,
            7 => self.volume = value,
            64 => self.sustain = on,
            66 => self.sostenuto = on,
            68 => self.rotor_fast = on,
            70 => self.percussion_fast = on,
            71 => self.percussion_loud = on,
            72 => self.percussion_high = on,
            73 => self.percussion = on,
            89 => self.keyclick = value,
            90 => self.leakage = value,
            93 => self.scanner = ScannerMode::from_cc93(value),
            95 => self.scanner_on = on,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyEvent {
    pub contact: bool,
    pub percussion_trigger: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kb3Keys {
    physical: [u64;2],
    sustain_held: [u64;2],
    sostenuto_held: [u64;2],
    sustain: bool,
    sostenuto: bool,
}
impl Kb3Keys {
    fn bit(note:u8) -> Result<(usize,u64),Kb3Error> {
        if note > 127 { return Err(Kb3Error::InvalidNote); }
        Ok(((note/64) as usize,1u64<<(note%64)))
    }
    pub fn physical_mask(&self)->[u64;2] { self.physical }
    pub fn sounding_mask(&self)->[u64;2] {
        core::array::from_fn(|i|self.physical[i]|self.sustain_held[i]|self.sostenuto_held[i])
    }
    pub fn physical_count(&self)->u32 {self.physical[0].count_ones()+self.physical[1].count_ones()}
    pub fn sounding_count(&self)->u32 {
        let m=self.sounding_mask();m[0].count_ones()+m[1].count_ones()
    }
    /// Apply pedal edges at event time, not at the next audio frame.
    pub fn set_pedals(&mut self,sustain:bool,sostenuto:bool) {
        if self.sustain && !sustain {self.sustain_held=[0;2];}
        if self.sostenuto != sostenuto {
            self.sostenuto_held=if sostenuto {self.physical} else {[0;2]};
        }
        self.sustain=sustain;self.sostenuto=sostenuto;
    }
    pub fn note_on(&mut self,note:u8,velocity:u8,percussion:bool)->Result<KeyEvent,Kb3Error> {
        let (w,b)=Self::bit(note)?;
        if velocity>127{return Err(Kb3Error::InvalidVelocity);}
        if velocity==0 {self.note_off(note)?;return Ok(KeyEvent::default());}
        if self.physical[w]&b!=0{return Ok(KeyEvent::default());}
        let first=self.physical_count()==0;
        self.physical[w]|=b;
        self.sustain_held[w]&=!b;
        Ok(KeyEvent{contact:true,percussion_trigger:first&&percussion})
    }
    pub fn note_off(&mut self,note:u8)->Result<(),Kb3Error>{
        let (w,b)=Self::bit(note)?;
        if self.physical[w]&b==0{return Ok(());}
        self.physical[w]&=!b;
        if self.sustain{self.sustain_held[w]|=b;}
        Ok(())
    }
    pub fn panic(&mut self){self.physical=[0;2];self.sustain_held=[0;2];self.sostenuto_held=[0;2];}
}

/// Minimal sine-bank patch. Controller/patch data remain independent
/// of the eventual editor and KDFX implementation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kb3Program {
    pub wheels:u8,
    pub lowest_midi:u8,
    pub drawbar_tunes:[i8;DRAWBARS],
    pub percussion_low:u8,
    pub percussion_high:u8,
    pub steal_drawbar:Option<u8>,
    pub sustain_enabled:bool,
    pub sostenuto_enabled:bool,
    /// Explicit linear output gain; no hidden limiter or normalization.
    pub output_gain:f32,
}
impl Default for Kb3Program {
    fn default()->Self{
        Self{wheels:79,lowest_midi:36,drawbar_tunes:[-12,7,0,12,19,24,28,31,36],
            percussion_low:3,percussion_high:4,steal_drawbar:Some(8),
            sustain_enabled:true,sostenuto_enabled:true,output_gain:0.15}
    }
}
impl Kb3Program {
    pub fn validate(&self)->Result<(),Kb3Error>{
        reserved_voices(self.wheels)?;
        if self.lowest_midi>127||self.percussion_low>=9||self.percussion_high>=9
            ||self.steal_drawbar.is_some_and(|d|d>=9)
            ||!self.output_gain.is_finite()||self.output_gain<0.0||self.output_gain>4.0{
            return Err(Kb3Error::InvalidProgram);
        }
        Ok(())
    }
}

/// One continuous phase bank for all notes; no per-note oscillator
/// allocation. Cached contacts are rebuilt only at event/control time.
#[derive(Clone, Debug)]
pub struct Kb3Tonewheels {
    program:Kb3Program,
    controls:Kb3Controls,
    keys:Kb3Keys,
    phase:[f32;MAX_WHEELS],
    increment:[f32;MAX_WHEELS],
    contact_gain:[f32;MAX_WHEELS],
    percussion_gain:[f32;MAX_WHEELS],
    rate:f32,
    percussion_env:f32,
    click_env:f32,
    rng:u32,
}
impl Kb3Tonewheels {
    pub fn new(program:Kb3Program,rate:f32)->Result<Self,Kb3Error>{
        program.validate()?;
        let rate=if rate.is_finite(){rate.clamp(8000.0,384000.0)}else{48000.0};
        let mut s=Self{program,controls:Kb3Controls::default(),keys:Kb3Keys::default(),
            phase:[0.0;MAX_WHEELS],increment:[0.0;MAX_WHEELS],contact_gain:[0.0;MAX_WHEELS],
            percussion_gain:[0.0;MAX_WHEELS],rate,percussion_env:0.0,click_env:0.0,rng:0x4b423300};
        for i in 0..program.wheels as usize{
            let hz=midi_key_to_hz((program.lowest_midi as f32+i as f32-60.0)*100.0);
            s.increment[i]=if hz<rate*0.46{hz/rate}else{0.0};
            s.phase[i]=(i as f32*0.618034)%1.0;
        }
        Ok(s)
    }
    pub fn program(&self)->&Kb3Program{&self.program}
    pub fn controls(&self)->Kb3Controls{self.controls}
    pub fn keys(&self)->&Kb3Keys{&self.keys}
    pub fn reserved_voices(&self)->usize{(self.program.wheels as usize+2)/2}
    pub fn remaining_vast_voices(&self)->usize{VOICE_BUDGET-self.reserved_voices()}
    pub fn set_controls(&mut self,ctl:Kb3Controls){
        self.controls=ctl;
        self.keys.set_pedals(ctl.sustain&&self.program.sustain_enabled,
            ctl.sostenuto&&self.program.sostenuto_enabled);
        if !ctl.percussion{self.percussion_env=0.0;}
        self.rebuild_contacts();
    }
    pub fn apply_cc(&mut self,cc:u8,value:u8)->Result<bool,Kb3Error>{
        let mut ctl=self.controls;
        let handled=ctl.apply_cc(cc,value)?;
        if handled{self.set_controls(ctl);}
        Ok(handled)
    }
    pub fn note_on(&mut self,note:u8,velocity:u8)->Result<KeyEvent,Kb3Error>{
        let e=self.keys.note_on(note,velocity,self.controls.percussion)?;
        if e.percussion_trigger{self.percussion_env=1.0;}
        if e.contact{self.click_env=self.controls.keyclick.min(127) as f32/127.0;}
        self.rebuild_contacts();Ok(e)
    }
    pub fn note_off(&mut self,note:u8)->Result<(),Kb3Error>{
        self.keys.note_off(note)?;self.rebuild_contacts();Ok(())
    }
    pub fn panic(&mut self){
        self.keys.panic();self.percussion_env=0.0;self.click_env=0.0;self.rebuild_contacts();
    }
    fn fold(&self,note:u8,drawbar:usize)->usize{
        let mut i=note as i32+self.program.drawbar_tunes[drawbar] as i32-self.program.lowest_midi as i32;
        while i<0{i+=12;}
        while i>=self.program.wheels as i32{i-=12;}
        i as usize
    }
    fn rebuild_contacts(&mut self){
        self.contact_gain=[0.0;MAX_WHEELS];self.percussion_gain=[0.0;MAX_WHEELS];
        let pc=(if self.controls.percussion_high{self.program.percussion_high}else{self.program.percussion_low}) as usize;
        for (w,mut mask) in self.keys.sounding_mask().into_iter().enumerate(){
            while mask!=0{
                let note=(w*64+mask.trailing_zeros() as usize) as u8;
                mask&=mask-1;
                for d in 0..DRAWBARS{
                    if self.controls.percussion&&self.program.steal_drawbar==Some(d as u8){continue;}
                    let raw=self.controls.drawbars[d].min(127);
                    // 8 equal steps, roughly 3 dB per step; approximation.
                    let step=(raw as u16*8+63)/127;
                    if step==0{continue;}
                    let gain=db_to_linear((step as f32-8.0)*3.0);
                    let i=self.fold(note,d);self.contact_gain[i]+=gain;
                }
                let i=self.fold(note,pc);self.percussion_gain[i]+=1.0;
            }
        }
    }
    fn sine(p:f32)->f32{
        let x=if p<0.25{p*4.0}else if p<0.75{2.0-p*4.0}else{p*4.0-4.0};
        let x2=x*x;
        x*(1.5707964-x2*(0.6459641-x2*0.0796926))
    }
    /// Mono organ bus prior to panning, scanner and rotary/KDFX. A fixed
    /// 95-wheel loop advances phase even in silence. No implicit limiter.
    pub fn render_frame(&mut self)->f32{
        let perc_scale=if self.controls.percussion_loud{0.5}else{0.25};
        let mut sum=0.0;
        for i in 0..self.program.wheels as usize{
            let inc=self.increment[i];
            if inc==0.0{continue;}
            let p=self.phase[i]+inc;
            self.phase[i]=if p>=1.0{p-1.0}else{p};
            let gain=self.contact_gain[i]+self.percussion_gain[i]*self.percussion_env*perc_scale;
            sum+=Self::sine(self.phase[i])*gain;
        }
        let decay=if self.controls.percussion_fast{0.22}else{0.6};
        self.percussion_env*=exp2_fast(-4.5/(self.rate*decay));
        if self.percussion_env<1.0e-6{self.percussion_env=0.0;}
        self.rng^=self.rng<<13;self.rng^=self.rng>>17;self.rng^=self.rng<<5;
        let noise=((self.rng>>8) as f32/8388608.0)-1.0;
        sum+=noise*self.click_env*0.1;
        self.click_env*=exp2_fast(-5.0/(self.rate*0.01));
        if self.click_env<1.0e-6{self.click_env=0.0;}
        sum*self.program.output_gain*(self.controls.expression.min(127) as f32/127.0)
            *(self.controls.volume.min(127) as f32/127.0)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn voice_reservation_includes_click_and_rounds_up(){
        assert_eq!(reserved_voices(24),Ok(13));assert_eq!(reserved_voices(79),Ok(40));
        assert_eq!(reserved_voices(95),Ok(48));assert_eq!(reserved_voices(96),Err(Kb3Error::InvalidWheelCount));
        assert_eq!(reserved_voices(23),Err(Kb3Error::InvalidWheelCount));
    }
    #[test]
    fn ribbon_endpoints_and_monotonicity(){
        assert_eq!((bipolar_cc(0),bipolar_cc(64),bipolar_cc(127)),(-127,0,127));
        for v in 1..=127{assert!(bipolar_cc(v)>=bipolar_cc(v-1));}
    }
    #[test]
    fn midi_aliases_and_all_scanner_positions(){
        let mut c=Kb3Controls::default();
        for (i,(a,b)) in [(6,12),(22,13),(23,14),(24,15),(25,16),(26,17),(27,18),(28,19),(1,20)].into_iter().enumerate(){
            c.apply_cc(a,20).unwrap();assert_eq!(c.drawbars[i],20);
            c.apply_cc(b,90).unwrap();assert_eq!(c.drawbars[i],90);
        }
        for m in [ScannerMode::Vib1,ScannerMode::Vib2,ScannerMode::Vib3,ScannerMode::Chor1,ScannerMode::Chor2,ScannerMode::Chor3]{
            c.apply_cc(93,m.cc93()).unwrap();assert_eq!(c.scanner,m);
        }
        c.apply_cc(89,42).unwrap();c.apply_cc(90,61).unwrap();
        assert_eq!((c.keyclick,c.leakage),(42,61));
        let old=c;assert_eq!(c.apply_cc(93,128),Err(Kb3Error::InvalidController));assert_eq!(old,c);
    }
    #[test]
    fn sustain_and_sostenuto_are_independent_and_event_ordered(){
        let mut k=Kb3Keys::default();
        k.note_on(60,100,true).unwrap();
        k.set_pedals(true,true);
        k.note_on(65,100,true).unwrap();
        k.note_off(60).unwrap();k.note_on(65,0,true).unwrap();
        assert_eq!(k.physical_count(),0);assert_eq!(k.sounding_count(),2);
        k.set_pedals(false,true);assert_eq!(k.sounding_count(),1);
        k.set_pedals(false,false);assert_eq!(k.sounding_count(),0);
        k.note_off(60).unwrap();assert_eq!(k.sounding_count(),0);
    }
    #[test]
    fn percussion_only_rearms_when_physical_keys_are_up(){
        let mut k=Kb3Keys::default();
        assert!(k.note_on(60,100,true).unwrap().percussion_trigger);
        assert!(!k.note_on(64,100,true).unwrap().percussion_trigger);
        assert!(!k.note_on(60,100,true).unwrap().contact);
        k.set_pedals(true,false);
        k.note_off(60).unwrap();k.note_off(64).unwrap();
        assert_eq!(k.sounding_count(),2);
        assert!(k.note_on(67,100,true).unwrap().percussion_trigger);
        k.panic();assert_eq!(k.sounding_count(),0);
    }
    #[test]
    fn phase_runs_idle_and_all_keys_share_bank(){
        let mut organ=Kb3Tonewheels::new(Kb3Program::default(),48000.0).unwrap();
        let phase=organ.phase;
        for _ in 0..64{assert_eq!(organ.render_frame(),0.0);}
        assert_ne!(organ.phase,phase);assert_eq!(organ.remaining_vast_voices(),8);
        for note in 0..128{organ.note_on(note,100).unwrap();}
        assert_eq!(organ.keys().physical_count(),128);assert_eq!(organ.reserved_voices(),40);
        let mut energy=0.0;
        for _ in 0..1024{let s=organ.render_frame();assert!(s.is_finite());energy+=s*s;}
        assert!(energy>0.0);
        organ.panic();assert_eq!(organ.render_frame(),0.0);
    }
    #[test]
    fn drawbar_steal_and_percussion_on_off_are_explicit(){
        let mut o=Kb3Tonewheels::new(Kb3Program::default(),48000.0).unwrap();
        let mut c=o.controls();
        c.drawbars=[0,0,0,0,0,0,0,0,127];
        c.keyclick=0;
        o.set_controls(c);
        o.note_on(60,100).unwrap();
        assert!(o.contact_gain.iter().all(|&g|g==0.0));
        assert!(o.percussion_env>0.0);
        o.apply_cc(73,0).unwrap();
        assert_eq!(o.percussion_env,0.0);
        let index=o.fold(60,8);
        assert_eq!(o.contact_gain[index],1.0);
        assert!(o.contact_gain.iter().enumerate().all(|(i,&g)|i==index||g==0.0));
    }
    #[test]
    fn disabled_pedals_and_zero_velocity_release(){
        let p=Kb3Program{sustain_enabled:false,sostenuto_enabled:false,..Default::default()};
        let mut o=Kb3Tonewheels::new(p,48000.0).unwrap();
        o.note_on(60,100).unwrap();o.apply_cc(64,127).unwrap();o.apply_cc(66,127).unwrap();
        o.note_on(60,0).unwrap();assert_eq!(o.keys().sounding_count(),0);
        assert_eq!(o.note_on(128,100),Err(Kb3Error::InvalidNote));
    }
}
