// SPDX-License-Identifier: BSD-3-Clause
//! Bounded sample-layer voice allocator. A mono keymap layer consumes one
//! hardware-style voice, independently of its generated DSP oscillators.
//! Host-owned storage; deliberately not embedded in SynthRack.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocationError {
    InvalidNote,
    InvalidProgram,
    /// True stereo keymaps need two independently rendered sample voices.
    StereoKeymap,
    /// Monophonic note priority needs a separate key lifecycle.
    UnsupportedCommon,
    /// Global controls cannot depend on note-local sources or disagree between layers.
    InvalidGlobals,
    /// A different global definition cannot revoice an existing global tail.
    GlobalsBusy,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Allocation {
    pub started: usize,
    pub stolen: usize,
    pub capacity_dropped: usize,
}

#[derive(Clone, Debug)]
struct Slot {
    voice: K2000Voice,
    program: K2000Program,
    note: u8,
    gate: bool,
    age: u64,
}
impl Default for Slot {
    fn default() -> Self {
        Self {
            voice: K2000Voice::new(), program: K2000Program::default(),
            note: 0, gate: false, age: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GlobalSpec {
    lfo:LfoSpec,
    asr:AsrSpec,
    fun:[FunSpec;2],
}
impl GlobalSpec {
    fn from_layer(l:&K2000Layer)->Self {
        Self{lfo:l.lfos[1],asr:l.asrs[1],fun:[l.funs[1],l.funs[3]]}
    }
    fn valid(self)->bool{
        fn shared(s:ControlSource)->bool{
            use ControlSource::*;
            matches!(s,Off|On|NegOn|ModWheel|BiModWheel|PitchWheel|AbsPitchWheel|DataSlider|BiDataSlider
                |FootPedal|VolumeCc7|PanCc10|ExpressionCc11|AuxBend1|AuxBend2|SustainSw|SostenutoSw|FreezeSw
                |MonoPressure|BiMonoPressure|ChanState|ChanCount|GRandV1|GRandV2
                |Lfo2|Lfo2Phase|Asr2|Fun2|Fun4|ByteBus|BiByteBus
                |ConstNeg75|ConstNeg50|ConstNeg25|ConstPos10|ConstPos25|ConstPos50|ConstPos75|ConstPos90)
        }
        shared(self.lfo.rate_ctl)&&shared(self.asr.trig_ctl)
            && self.fun.iter().all(|f|shared(f.input_a)&&shared(f.input_b))
    }
}
#[derive(Clone, Debug)]
pub(super) struct ChannelGlobals {
    spec:GlobalSpec,
    pub(super) state:K2000GlobalState,
    fun:FunBankState,
}
impl ChannelGlobals{
    pub(super) fn from_layers(layers:&[K2000Layer],common:ProgramCommon)->Result<Option<Self>,AllocationError>{
        if common.flags&ProgramCommon::FLAG_GLOBALS==0{return Ok(None);}
        let mut specs=layers.iter().filter(|l|l.zone.is_populated()).map(GlobalSpec::from_layer);
        let first=specs.next().ok_or(AllocationError::InvalidGlobals)?;
        if !first.valid()||specs.any(|x|x!=first){return Err(AllocationError::InvalidGlobals);}
        Ok(Some(Self::new(first)))
    }
    pub(super) fn same_definition(&self, other: &Self) -> bool { self.spec == other.spec }
    fn new(spec:GlobalSpec)->Self{
        let mut state=K2000GlobalState{rng:0xa5a5_5a5a,..Default::default()};
        state.lfo2.reset(spec.lfo);
        state.lfo2_out=(spec.lfo.shape.evaluate(state.lfo2.phase),sin_turns(state.lfo2.phase));
        let mut fun=FunBankState::default();fun.reset();
        Self{spec,state,fun}
    }
    pub(super) fn step(&mut self,rate:f32,ctl:K2000Controllers,bus:Option<u8>,count:u8){
        let dt=1.0/rate;
        let rt=LayerRuntime::default();
        let read=|src,state:&K2000GlobalState|read_control_source(src,&rt,state,ctl,bus,1.0,count,true);
        let rate_ctl=read(self.spec.lfo.rate_ctl,&self.state);
        self.state.lfo2_out=self.state.lfo2.step(self.spec.lfo,rate_ctl,dt);
        let trig=read(self.spec.asr.trig_ctl,&self.state)>0.5;
        self.state.asr2_out=self.state.asr2.step(self.spec.asr,trig,dt);
        self.fun.clock_accum+=FUN_CONTROL_RATE_HZ*dt;
        if self.fun.clock_accum>=1.0{
            self.fun.clock_accum-=floor_f32(self.fun.clock_accum);
            self.state.grand_v[0]=next_rng(&mut self.state.rng);
            self.state.grand_v[1]=(0.995*self.state.grand_v[1]+0.05*next_rng(&mut self.state.rng)).clamp(-1.0,1.0);
            for (j,spec) in self.spec.fun.into_iter().enumerate(){
                let a=read(spec.input_a,&self.state);
                let b=read(spec.input_b,&self.state);
                self.state.fun2_4[j]=self.fun.evaluate_one(j*2+1,spec.equation,a,b,spec.input_b.is_unipolar(),1.0/FUN_CONTROL_RATE_HZ);
            }
        }
    }
}

/// A single-channel pool of mono sample layers. N=24 models the documented
/// K2000 mono sample-voice capacity, not 24 three-layer note slots.
/// The exact hardware stealing score and stereo cost are not yet modeled.
#[derive(Clone, Debug)]
pub struct LayerPool<const N: usize = 24> {
    slots: [Slot; N],
    age: u64,
    rate: f32,
    controllers: K2000Controllers,
    globals: Option<ChannelGlobals>,
}
impl<const N: usize> LayerPool<N> {
    pub fn new(rate: f32) -> Self {
        Self {
            slots: core::array::from_fn(|_| Slot::default()), age: 0,
            rate: if rate.is_finite() { rate.clamp(8_000.0,384_000.0) } else {48_000.0},
            controllers: K2000Controllers::default(),
            globals:None,
        }
    }
    pub fn active_layers(&self) -> usize {
        self.slots.iter().filter(|s|s.voice.is_active()).count()
    }
    pub fn active_layers_for_note(&self, note:u8) -> usize {
        self.slots.iter().filter(|s|s.note==note && s.voice.is_active()).count()
    }
    pub fn controllers(&self) -> K2000Controllers { self.controllers }
    pub fn set_controllers(&mut self, next:K2000Controllers) {
        // Latch only the notes already down at the pedal transition,
        // including multiple MIDI events before the next audio frame.
        if self.controllers.sostenuto()!=next.sostenuto() {
            for s in &mut self.slots {
                let rt=&mut s.voice.layers[0];
                rt.sostenuto_held=next.sostenuto() && rt.active && rt.key_down
                    && s.program.layers[0].zone.flags & LayerZone::FLAG_SOSTENUTO !=0;
                s.voice.prev_sostenuto=next.sostenuto();
            }
        }
        self.controllers=next;
    }
    pub fn panic(&mut self) {
        for s in &mut self.slots {s.voice.reset();s.gate=false;}
    }
    pub fn note_off(&mut self,note:u8,velocity:u8) {
        for s in &mut self.slots {
            if s.gate&&s.note==note {
                s.gate=false;
                s.voice.note_off(&s.program,velocity,self.rate,self.controllers);
            }
        }
    }
    /// Select before rendering silence to start the free-running globals
    /// at program selection, not at the first note. Identical definitions
    /// retain phase. A changed definition cannot replace sounding tails.
    pub fn select_program(&mut self,program:&K2000Program)->Result<(),AllocationError>{
        if !program.is_valid(){return Err(AllocationError::InvalidProgram);}
        self.select_globals(&program.layers,program.common)
    }
    fn select_globals(&mut self,layers:&[K2000Layer],common:ProgramCommon)->Result<(),AllocationError>{
        let next=ChannelGlobals::from_layers(layers,common)?;
        if next.as_ref().map(|g|g.spec)==self.globals.as_ref().map(|g|g.spec){return Ok(());}
        if self.slots.iter().any(|s|s.voice.is_active()&&s.voice.external_globals){
            return Err(AllocationError::GlobalsBusy);
        }
        self.globals=next;
        Ok(())
    }
    pub fn note_on(&mut self,program:&K2000Program,note:u8,velocity:u8)->Result<Allocation,AllocationError>{
        self.start(&program.layers,program.common,note,velocity)
    }
    pub fn drum_note_on(&mut self,program:&K2000DrumProgram,note:u8,velocity:u8)->Result<Allocation,AllocationError>{
        self.start(&program.layers,program.common,note,velocity)
    }
    fn single(layer:K2000Layer,common:ProgramCommon)->K2000Program{
        K2000Program{layers:[layer,K2000Layer::unpopulated(),K2000Layer::unpopulated()],common}
    }
    fn start(&mut self,layers:&[K2000Layer],common:ProgramCommon,note:u8,velocity:u8)->Result<Allocation,AllocationError>{
        if note>127||velocity>127 {return Err(AllocationError::InvalidNote);}
        if velocity==0 {self.note_off(note,64);return Ok(Allocation::default());}
        if common.flags&(ProgramCommon::FLAG_MONOPHONIC|ProgramCommon::FLAG_LEGATO|ProgramCommon::FLAG_PORTAMENTO)!=0{
            return Err(AllocationError::UnsupportedCommon);
        }
        // Validate all populated layers before touching the sounding pool.
        for layer in layers.iter().filter(|l|l.zone.is_populated()){
            if !Self::single(*layer,common).is_valid(){return Err(AllocationError::InvalidProgram);}
            if layer.keymap.is_stereo(){return Err(AllocationError::StereoKeymap);}
        }
        self.select_globals(layers,common)?;
        self.age=self.age.wrapping_add(1);
        let mut allocated=[false;N];
        let mut result=Allocation::default();
        for layer in layers.iter().filter(|l|l.zone.is_populated()){
            if note<layer.zone.lo_key||note>layer.zone.hi_key||velocity<layer.zone.lo_vel||velocity>layer.zone.hi_vel{continue;}
            let program=Self::single(*layer,common);
            let mut voice=K2000Voice::new();
            if let Some(g)=&self.globals{voice.global=g.state;voice.external_globals=true;}
            voice.note_on(&program,note,velocity,self.rate,self.controllers);
            if !voice.is_active(){continue;}
            voice.prev_sostenuto=self.controllers.sostenuto();
            let free=(0..N).find(|&i|!allocated[i]&&!self.slots[i].voice.is_active());
            let selected=free.or_else(||{
                let mut victim:Option<usize>=None;
                for i in 0..N {
                    if allocated[i]{continue;}
                    if victim.is_none_or(|j|{
                        let a=self.priority(i);let b=self.priority(j);
                        a<b || (a==b && self.slots[i].age<self.slots[j].age)
                    }){victim=Some(i);}
                }
                victim
            });
            if let Some(i)=selected {
                if self.slots[i].voice.is_active(){result.stolen+=1;}
                self.slots[i]=Slot{voice,program,note,gate:true,age:self.age};
                allocated[i]=true;result.started+=1;
            }else{result.capacity_dropped+=1;}
            if layer.zone.flags&LayerZone::FLAG_OPAQUE!=0{break;}
        }
        Ok(result)
    }
    fn priority(&self,i:usize)->f32{
        let s=&self.slots[i];
        let rt=&s.voice.layers[0];
        let sustained=(self.controllers.sustain()&&s.program.layers[0].zone.flags&LayerZone::FLAG_SUSTAIN!=0)||rt.sostenuto_held;
        // Documented ordering; amplitude and low-key bonuses bounded so
        // releases cannot outrank physically held notes.
        let class=if rt.key_down{100.0}else if sustained{60.0}else{15.0};
        class+25.0*rt.envs[0].level.clamp(0.0,1.0)+
            f32::from(127u8.saturating_sub(s.note))*0.05
    }
    pub fn render_frame(&mut self,bus_word:Option<u8>,sample_bank:Option<&SampleBank>,
        extended:Option<&dyn ExtendedMemory>)->[f32;2]{
        let mut notes=[false;128];
        for s in &self.slots {if s.gate&&s.voice.is_active(){notes[s.note as usize]=true;}}
        let count=notes.iter().filter(|&&n|n).count() as u8;
        // Exactly one tick per rendered frame, including silent frames.
        if let Some(g)=&mut self.globals{g.step(self.rate,self.controllers,bus_word,count);}
        let snapshot=self.globals.as_ref().map(|g|g.state);
        let mut mix=[0.0;2];
        for s in &mut self.slots {
            if !s.voice.is_active(){s.gate=false;continue;}
            s.voice.active_channel_notes=count;
            if s.voice.external_globals{if let Some(g)=snapshot{s.voice.global=g;}}
            let pair=s.voice.step_stereo(&s.program,self.rate,s.gate,self.controllers,bus_word,sample_bank,extended,K2000AudioInput::InternalKeymap,None);
            for i in 0..2{mix[i]+=pair[i];}
        }
        mix
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn channel_globals_run_before_notes_and_are_shared_without_retrigger(){
        let mut pool=LayerPool::<6>::new(48000.0);
        let mut p=K2000Program::default();
        p.common.flags|=ProgramCommon::FLAG_GLOBALS;
        let l=&mut p.layers[0];
        l.lfos[1]=LfoSpec{min_rate:encode_lfo_rate_hz(5.0),max_rate:0,rate_ctl:ControlSource::Off,shape:LfoShape::Sine,phase:64};
        l.asrs[1]=AsrSpec{trig_ctl:ControlSource::On,mode:AsrMode::Hold,delay:0,attack:0,release:0};
        l.funs[1]=FunSpec{input_a:ControlSource::On,input_b:ControlSource::ConstNeg25,equation:FunEquation::Add};
        l.funs[3]=FunSpec{input_a:ControlSource::Fun2,input_b:ControlSource::ConstPos50,equation:FunEquation::Mul};
        p.layers[1]=p.layers[0];
        pool.select_program(&p).unwrap();
        for _ in 0..480{pool.render_frame(None,None,None);}
        let g=pool.globals.as_ref().unwrap();
        assert!(g.state.lfo2.phase>0.25);
        assert_eq!(g.state.asr2_out,1.0);
        assert_eq!(g.state.fun2_4,[0.75,0.375]);
        let phase=g.state.lfo2.phase;
        pool.note_on(&p,60,100).unwrap();
        assert_eq!(pool.globals.as_ref().unwrap().state.lfo2.phase,phase);
        pool.render_frame(None,None,None);
        pool.note_on(&p,64,100).unwrap();
        pool.render_frame(None,None,None);
        let shared=pool.globals.as_ref().unwrap().state.lfo2_out;
        assert_eq!(pool.active_layers(),4);
        for s in pool.slots.iter().filter(|s|s.voice.is_active()){
            assert_eq!(s.voice.global.lfo2_out,shared);
        }
        let mut changed=p;changed.layers[0].lfos[1].phase=0;changed.layers[1].lfos[1].phase=0;
        assert_eq!(pool.select_program(&changed),Err(AllocationError::GlobalsBusy));
        let mut invalid=p;invalid.layers[0].funs[1].input_a=ControlSource::AttVel;
        assert_eq!(pool.select_program(&invalid),Err(AllocationError::InvalidGlobals));
        pool.panic();pool.select_program(&changed).unwrap();
    }
    #[test]
    fn three_layers_consume_three_voices_and_32_zone_map_is_not_truncated_to_three(){
        let mut pool=LayerPool::<24>::new(48000.0);
        let program=K2000Preset::GrandAndStrings.build();
        for note in 60..68{
            assert_eq!(pool.note_on(&program,note,100).unwrap().started,3);
        }
        assert_eq!(pool.active_layers(),24);
        pool.note_off(60,64);
        let result=pool.note_on(&program,72,100).unwrap();
        assert_eq!(result,Allocation{started:3,stolen:3,capacity_dropped:0});
        assert_eq!(pool.active_layers_for_note(60),0);
        assert_eq!(pool.active_layers_for_note(61),3);
        pool.panic();
        let drum=K2000DrumProgram{layers:[K2000Layer::default();32],common:ProgramCommon::default()};
        let result=pool.drum_note_on(&drum,48,100).unwrap();
        assert_eq!(result,Allocation{started:24,stolen:0,capacity_dropped:8});
        assert_eq!(pool.active_layers_for_note(48),24);
        assert!(pool.render_frame(None,None,None).iter().all(|v|v.is_finite()));
    }
    #[test]
    fn zones_and_opaque_priority_do_not_spend_ineligible_voices(){
        let mut pool=LayerPool::<4>::new(48000.0);
        let mut p=K2000Program::default();
        p.layers=[K2000Layer::default();3];
        p.layers[0].zone.hi_key=40;
        p.layers[1].zone.flags|=LayerZone::FLAG_OPAQUE;
        assert_eq!(pool.note_on(&p,60,100).unwrap().started,1);
        assert_eq!(pool.active_layers(),1);
        let mut invalid=p;invalid.layers[0].keymap.mode_flags|=8;
        assert_eq!(pool.note_on(&invalid,61,100),Err(AllocationError::StereoKeymap));
        assert_eq!(pool.active_layers(),1);
        assert_eq!(pool.note_on(&p,60,0).unwrap(),Allocation::default());
        assert!(!pool.slots[0].gate);
    }
    #[test]
    fn sostenuto_captures_only_already_held_layers(){
        let mut pool=LayerPool::<4>::new(48000.0);
        let p=K2000Program::default();
        pool.note_on(&p,60,100).unwrap();
        let mut ctl=pool.controllers();ctl.pedals|=K2000Controllers::PEDAL_SOSTENUTO;
        pool.set_controllers(ctl);
        pool.note_on(&p,62,100).unwrap();
        pool.note_off(60,64);pool.note_off(62,64);
        assert!(pool.slots[0].voice.layers[0].sostenuto_held);
        assert!(!pool.slots[1].voice.layers[0].sostenuto_held);
        ctl.pedals=0;pool.set_controllers(ctl);
        assert!(!pool.slots[0].voice.layers[0].sostenuto_held);
    }
    #[test]
    fn note_on_rejects_note_out_of_range(){
        let mut pool=LayerPool::<4>::new(48000.0);
        let p=K2000Program::default();
        assert_eq!(pool.note_on(&p,128,100),Err(AllocationError::InvalidNote));
        assert_eq!(pool.active_layers(),0);
    }
    #[test]
    fn invalid_program_rejected_before_allocating(){
        let mut pool=LayerPool::<4>::new(48000.0);
        let mut p=K2000Program::default();
        p.layers[0].zone.lo_key=20;
        p.layers[0].zone.hi_key=10;
        assert_eq!(pool.note_on(&p,60,100),Err(AllocationError::InvalidProgram));
        assert_eq!(pool.active_layers(),0);
    }
    #[test]
    fn monophonic_flags_rejected_before_allocating(){
        let mut pool=LayerPool::<4>::new(48000.0);
        let mut p=K2000Program::default();
        p.common.flags|=ProgramCommon::FLAG_MONOPHONIC;
        assert_eq!(pool.note_on(&p,60,100),Err(AllocationError::UnsupportedCommon));
        assert_eq!(pool.active_layers(),0);
    }
    #[test]
    fn unpopulated_layers_start_zero_voices(){
        let mut pool=LayerPool::<4>::new(48000.0);
        let p=K2000Program{layers:[K2000Layer::unpopulated();3],common:ProgramCommon::default()};
        assert_eq!(pool.note_on(&p,60,100),Ok(Allocation::default()));
        assert_eq!(pool.active_layers(),0);
    }
    #[test]
    fn panic_resets_all_voices(){
        let mut pool=LayerPool::<4>::new(48000.0);
        let p=K2000Program::default();
        pool.note_on(&p,60,100).unwrap();
        assert!(pool.active_layers()>0);
        pool.panic();
        assert_eq!(pool.active_layers(),0);
        for s in &pool.slots { assert!(!s.gate); }
    }
    #[test]
    fn note_off_releases_gates_and_render_stays_finite(){
        let mut pool=LayerPool::<4>::new(48000.0);
        let p=K2000Program::default();
        pool.note_on(&p,60,100).unwrap();
        pool.note_off(60,64);
        for _ in 0..32 {
            assert!(pool.render_frame(None,None,None).iter().all(|v|v.is_finite()));
        }
    }
    #[test]
    fn render_frame_is_deterministic_across_identical_pools(){
        let mut a=LayerPool::<4>::new(48000.0);
        let mut b=LayerPool::<4>::new(48000.0);
        let p=K2000Program::default();
        a.note_on(&p,60,100).unwrap();
        b.note_on(&p,60,100).unwrap();
        for _ in 0..64 {
            let ra=a.render_frame(None,None,None);
            let rb=b.render_frame(None,None,None);
            assert_eq!(ra,rb);
            assert!(ra.iter().all(|v|v.is_finite()));
        }
    }
}
