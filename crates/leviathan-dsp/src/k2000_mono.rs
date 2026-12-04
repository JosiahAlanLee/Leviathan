// SPDX-License-Identifier: BSD-3-Clause
//! Fixed-storage, single-channel monophonic program host.
//! Separate from the polyphonic LayerPool until the multichannel allocator
//! can account for both under one shared hardware voice budget.
use super::*;
use super::layers::{AllocationError,ChannelGlobals};

#[derive(Clone, Debug)]
pub struct MonoProgram {
    program: K2000Program,
    pub(super) voice: K2000Voice,
    globals: Option<ChannelGlobals>,
    // Ordered unique MIDI keys; newest is at the end. Velocity captured
    // per key so returning to an older held key restores its own value.
    order:[u8;128],
    velocity:[u8;128],
    len:usize,
    rate:f32,
    controllers:K2000Controllers,
}
impl MonoProgram {
    pub fn new(program:K2000Program,rate:f32)->Result<Self,AllocationError>{
        if !program.is_valid(){return Err(AllocationError::InvalidProgram);}
        if program.common.flags&ProgramCommon::FLAG_MONOPHONIC==0{return Err(AllocationError::UnsupportedCommon);}
        if program.layers.iter().any(|l|l.zone.is_populated()&&l.keymap.is_stereo()){
            return Err(AllocationError::StereoKeymap);
        }
        let globals=ChannelGlobals::from_layers(&program.layers,program.common)?;
        Ok(Self{program,voice:K2000Voice::new(),globals,order:[0;128],velocity:[0;128],len:0,
            rate:if rate.is_finite(){rate.clamp(8_000.0,384_000.0)}else{48_000.0},
            controllers:K2000Controllers::default()})
    }
    pub fn program(&self)->&K2000Program{&self.program}
    pub fn selected_key(&self)->Option<u8>{self.len.checked_sub(1).map(|i|self.order[i])}
    pub fn held_keys(&self)->usize{self.len}
    pub fn active_layers(&self)->usize{
        self.voice.layers.iter().filter(|l|l.active&&!l.envs[0].is_finished()).count()
    }
    pub fn controllers(&self)->K2000Controllers{self.controllers}
    pub fn set_controllers(&mut self,next:K2000Controllers){
        if self.controllers.sostenuto()!=next.sostenuto(){
            for (i,l) in self.voice.layers.iter_mut().enumerate(){
                l.sostenuto_held=next.sostenuto()&&l.active&&l.key_down
                    &&self.program.layers[i].zone.flags&LayerZone::FLAG_SOSTENUTO!=0;
            }
            self.voice.prev_sostenuto=next.sostenuto();
        }
        self.controllers=next;
    }
    pub fn panic(&mut self){
        self.len=0;self.velocity=[0;128];self.voice.reset();
    }
    fn remove_key(&mut self,note:u8)->bool{
        let Some(i)=self.order[..self.len].iter().position(|&k|k==note) else{return false;};
        self.order.copy_within(i+1..self.len,i);self.len-=1;
        self.velocity[note as usize]=0;
        true
    }
    fn refresh_globals(&mut self){
        self.voice.active_channel_notes=self.len.min(127) as u8;
        if let Some(g)=&self.globals{
            self.voice.global=g.state;self.voice.external_globals=true;
        }
    }
    fn retarget(&mut self,note:u8){
        self.refresh_globals();
        self.voice.note_on(&self.program,note,self.velocity[note as usize],self.rate,self.controllers);
        self.voice.prev_sostenuto=self.controllers.sostenuto();
    }
    pub fn note_on(&mut self,note:u8,velocity:u8)->Result<(),AllocationError>{
        if note>127||velocity>127{return Err(AllocationError::InvalidNote);}
        if velocity==0{return self.note_off(note,64);}
        // Duplicate note-on moves this key to the newest position. This
        // MIDI1 host treats repeated same-key presses as one logical key.
        self.remove_key(note);
        self.order[self.len]=note;self.len+=1;self.velocity[note as usize]=velocity;
        self.retarget(note);
        Ok(())
    }
    pub fn note_off(&mut self,note:u8,velocity:u8)->Result<(),AllocationError>{
        if note>127||velocity>127{return Err(AllocationError::InvalidNote);}
        let was_selected=self.selected_key()==Some(note);
        if !self.remove_key(note){return Ok(());}
        if was_selected{
            if let Some(key)=self.selected_key(){self.retarget(key);}
            else{self.voice.note_off(&self.program,velocity,self.rate,self.controllers);}
        }
        Ok(())
    }
    /// Current sounding pitch of a layer in cents relative to C4; the
    /// result excludes keymap transposition and subsequent modulation.
    pub fn layer_pitch(&self,layer:usize)->Option<f32>{
        self.voice.layers.get(layer).filter(|l|l.active&&!l.envs[0].is_finished())
            .map(|l|l.glide_cents_from_c4)
    }
    pub fn render_frame(&mut self,bus_word:Option<u8>,sample_bank:Option<&SampleBank>,
        extended:Option<&dyn ExtendedMemory>)->[f32;2]{
        if let Some(g)=&mut self.globals{
            g.step(self.rate,self.controllers,bus_word,self.len.min(127) as u8);
        }
        self.refresh_globals();
        self.voice.step_stereo(&self.program,self.rate,self.len!=0,self.controllers,bus_word,
            sample_bank,extended,K2000AudioInput::InternalKeymap,None)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn program(flags:u8)->K2000Program{
        let mut p=K2000Program::default();
        p.common.flags=ProgramCommon::FLAG_MONOPHONIC|flags;
        p.common.portamento_rate=encode_portamento_rate(12.0);
        p
    }
    fn frames(m:&mut MonoProgram,n:usize){for _ in 0..n{let p=m.render_frame(None,None,None);assert!(p.iter().all(|v|v.is_finite()));}}
    #[test]
    fn priority_fallback_and_nonselected_release(){
        let mut m=MonoProgram::new(program(ProgramCommon::FLAG_LEGATO),48000.0).unwrap();
        m.note_on(60,90).unwrap();m.note_on(67,110).unwrap();m.note_on(72,80).unwrap();
        assert_eq!(m.selected_key(),Some(72));assert_eq!(m.held_keys(),3);
        m.note_off(67,64).unwrap();assert_eq!(m.selected_key(),Some(72));
        m.note_off(72,64).unwrap();assert_eq!(m.selected_key(),Some(60));
        assert_eq!(m.voice.layers[0].vel_u7,90);
        assert_eq!(m.layer_pitch(0),Some(0.0));
        m.note_on(60,100).unwrap();assert_eq!(m.held_keys(),1);
        m.note_on(60,0).unwrap();assert_eq!(m.selected_key(),None);
        assert!(!m.voice.layers[0].key_down);
        m.panic();assert_eq!(m.active_layers(),0);
    }
    #[test]
    fn legato_continues_only_when_a_key_was_held(){
        let mut m=MonoProgram::new(program(ProgramCommon::FLAG_LEGATO),48000.0).unwrap();
        m.note_on(60,100).unwrap();frames(&mut m,48);
        let env=m.voice.layers[0].envs[0];
        assert!(env.level>0.0);
        m.note_on(64,100).unwrap();
        assert_eq!(m.voice.layers[0].envs[0].level,env.level);
        assert_eq!(m.voice.layers[0].envs[0].seg_progress,env.seg_progress);
        m.note_off(64,64).unwrap();
        assert_eq!(m.voice.layers[0].envs[0].level,env.level);
        m.note_off(60,64).unwrap();
        m.note_on(67,100).unwrap();
        assert_eq!(m.voice.layers[0].envs[0].level,0.0);
        let mut n=MonoProgram::new(program(0),48000.0).unwrap();
        n.note_on(60,100).unwrap();frames(&mut n,48);
        n.note_on(64,100).unwrap();assert_eq!(n.voice.layers[0].envs[0].level,0.0);
    }
    #[test]
    fn glide_rate_interruption_and_attack_portamento(){
        let p=program(ProgramCommon::FLAG_PORTAMENTO|ProgramCommon::FLAG_LEGATO);
        let rate=p.common.portamento_keys_per_second();
        assert!((rate-12.0).abs()<0.25);
        assert_eq!(decode_portamento_rate(0),1.0);assert_eq!(decode_portamento_rate(255),3000.0);
        let mut m=MonoProgram::new(p,48000.0).unwrap();
        m.note_on(60,100).unwrap();m.note_on(72,100).unwrap();
        assert_eq!(m.layer_pitch(0),Some(0.0));
        frames(&mut m,4800);
        let reached=m.layer_pitch(0).unwrap();
        assert!((reached-rate*10.0).abs()<0.15);
        m.note_on(67,100).unwrap();assert_eq!(m.layer_pitch(0),Some(reached));
        m.note_off(67,64).unwrap();assert_eq!(m.layer_pitch(0),Some(reached));
        m.note_off(72,64).unwrap();m.note_off(60,64).unwrap();
        m.note_on(72,100).unwrap();assert_eq!(m.layer_pitch(0),Some(1200.0));
        let mut attack=p;attack.common.flags|=ProgramCommon::FLAG_ATTACK_PORTAMENTO;
        let mut a=MonoProgram::new(attack,48000.0).unwrap();
        a.note_on(60,100).unwrap();a.note_off(60,64).unwrap();
        a.note_on(72,100).unwrap();assert_eq!(a.layer_pitch(0),Some(0.0));
    }
    #[test]
    fn globals_run_in_silence_and_do_not_reset_on_key_change(){
        let mut p=program(ProgramCommon::FLAG_GLOBALS|ProgramCommon::FLAG_LEGATO);
        p.layers[0].lfos[1].phase=64;
        let mut m=MonoProgram::new(p,48000.0).unwrap();
        frames(&mut m,100);
        let phase=m.globals.as_ref().unwrap().state.lfo2.phase;
        m.note_on(60,100).unwrap();m.note_on(65,100).unwrap();
        assert_eq!(m.globals.as_ref().unwrap().state.lfo2.phase,phase);
        frames(&mut m,1);
        assert_eq!(m.voice.global.lfo2_out,m.globals.as_ref().unwrap().state.lfo2_out);
    }
    #[test]
    fn new_rejects_non_monophonic_program(){
        let mut p=program(0);
        p.common.flags&=!ProgramCommon::FLAG_MONOPHONIC;
        assert_eq!(MonoProgram::new(p,48000.0).unwrap_err(),AllocationError::UnsupportedCommon);
    }
    #[test]
    fn note_on_and_note_off_reject_out_of_range(){
        let mut m=MonoProgram::new(program(0),48000.0).unwrap();
        assert_eq!(m.note_on(128,64),Err(AllocationError::InvalidNote));
        assert_eq!(m.note_on(64,128),Err(AllocationError::InvalidNote));
        assert_eq!(m.note_off(128,64),Err(AllocationError::InvalidNote));
        assert_eq!(m.note_off(64,128),Err(AllocationError::InvalidNote));
        assert_eq!(m.held_keys(),0);
        assert_eq!(m.selected_key(),None);
    }
    #[test]
    fn releasing_all_keys_releases_the_voice(){
        let mut m=MonoProgram::new(program(0),48000.0).unwrap();
        m.note_on(60,100).unwrap();frames(&mut m,48);
        assert!(m.held_keys()>0);
        m.note_off(60,64).unwrap();
        assert_eq!(m.held_keys(),0);
        assert_eq!(m.selected_key(),None);
        assert!(m.render_frame(None,None,None).iter().all(|v|v.is_finite()));
    }
    #[test]
    fn reset_clears_keys_and_silences(){
        let mut m=MonoProgram::new(program(0),48000.0).unwrap();
        m.note_on(60,100).unwrap();frames(&mut m,48);
        assert!(m.held_keys()>0);
        m.panic();
        assert_eq!(m.held_keys(),0);
        assert_eq!(m.selected_key(),None);
        assert_eq!(m.active_layers(),0);
        assert_eq!(m.layer_pitch(0),None);
        assert!(m.render_frame(None,None,None).iter().all(|v|v.is_finite()));
    }
    #[test]
    fn duplicate_note_on_moves_key_to_newest_position(){
        let mut m=MonoProgram::new(program(0),48000.0).unwrap();
        m.note_on(60,100).unwrap();
        m.note_on(67,100).unwrap();
        m.note_on(60,110).unwrap();
        assert_eq!(m.held_keys(),2);
        assert_eq!(m.selected_key(),Some(60));
        m.note_off(60,64).unwrap();
        assert_eq!(m.selected_key(),Some(67));
    }
    #[test]
    fn note_on_with_zero_velocity_releases(){
        let mut m=MonoProgram::new(program(0),48000.0).unwrap();
        m.note_on(60,100).unwrap();frames(&mut m,16);
        m.note_on(60,0).unwrap();
        assert_eq!(m.held_keys(),0);
        assert_eq!(m.selected_key(),None);
    }
    #[test]
    fn determinism_same_inputs_same_output(){
        let mut a=MonoProgram::new(program(0),48000.0).unwrap();
        let mut b=MonoProgram::new(program(0),48000.0).unwrap();
        a.note_on(60,100).unwrap();b.note_on(60,100).unwrap();
        for _ in 0..128{
            let p=a.render_frame(None,None,None);
            let q=b.render_frame(None,None,None);
            assert_eq!(p,q);
        }
    }
    #[test]
    fn non_finite_rate_falls_back_and_renders_finite(){
        let mut m=MonoProgram::new(program(0),f32::NAN).unwrap();
        m.note_on(60,100).unwrap();
        assert!(m.render_frame(None,None,None).iter().all(|v|v.is_finite()));
        let mut m2=MonoProgram::new(program(0),1.0).unwrap();
        m2.note_on(60,100).unwrap();
        assert!(m2.render_frame(None,None,None).iter().all(|v|v.is_finite()));
    }
    #[test]
    fn release_and_retrigger_resets_voice(){
        let mut m=MonoProgram::new(program(0),48000.0).unwrap();
        m.note_on(60,100).unwrap();frames(&mut m,48);
        m.note_off(60,64).unwrap();frames(&mut m,480);
        m.note_on(60,100).unwrap();
        assert_eq!(m.held_keys(),1);
        assert!(m.render_frame(None,None,None).iter().all(|v|v.is_finite()));
    }
}
