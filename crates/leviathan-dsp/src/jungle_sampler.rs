//! Tracker adapter for independent Jungle grain and output processors.
//! The bank/region is captured on attack; no legacy timbre macros are
//! reinterpreted as stretch settings.
use crate::{
    jungle_stretch::{GrainPlayer,StretchParams,GateRelease},
    jungle_converter::{SamplerConverter,ConverterModel,ClockTracking},
    jungle_filter::{TrackingFilter,FilterModel},
    sampler::{ExtendedMemory,SamplerWindow,C4_HZ},
    lock_param,
};
use leviathan_core::SoundLock;

#[derive(Clone,Copy,Debug,Default,PartialEq)]
pub struct JungleLane {
    pub grain:Option<StretchParams>,
    pub release:GateRelease,
    pub converter:ConverterModel,
    pub filter:FilterModel,
}
impl JungleLane {
    pub fn active(self)->bool{self.grain.is_some()||self.converter!=ConverterModel::Bypass||self.filter!=FilterModel::Bypass}
    pub fn is_valid(self)->bool{
        let valid=|x:f32,lo:f32,hi:f32|x.is_finite()&&(lo..=hi).contains(&x);
        self.grain.is_none_or(|p|valid(p.anchor_rate,0.0,2.0)&&valid(p.pitch_ratio,0.125,8.0)
            &&valid(p.cycle_ms,2.5,60.0)&&valid(p.overlap,0.05,0.5))
        && match self.release{GateRelease::OneShot=>true,GateRelease::Seconds(x)=>valid(x,0.0,10.0)}
        && match self.converter{ConverterModel::S950{clock_hz,..}=>valid(clock_hz,1000.0,100000.0),_=>true}
        && match self.filter{FilterModel::Butterworth6{cutoff_hz,..}=>valid(cutoff_hz,40.0,20000.0),_=>true}
    }
}
#[derive(Clone,Debug,Default)]
pub(crate) struct JungleVoice{
    grain:GrainPlayer,converter:SamplerConverter,filter:TrackingFilter,
    bank:Option<usize>,start:usize,end:usize,region_start:usize,region_end:usize,
    pcm_len:usize,source_rate:f32,looping:bool,
}
impl JungleVoice{
    pub(crate) fn reset(&mut self){*self=Self::default();}
    pub(crate) fn effects(&mut self,x:f32,rate:f32,pitch_ratio:f32,settings:JungleLane)->f32{
        self.converter.set_model(settings.converter);
        self.filter.set_model(settings.filter);
        self.filter.process(self.converter.process([x,x],rate,pitch_ratio),rate,pitch_ratio)[0]
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step(&mut self,memory:&dyn ExtendedMemory,rate:f32,pitch_ratio:f32,
        raw:&SoundLock,lock:&SoundLock,window:SamplerWindow,gate:bool,trigger:Option<f32>,settings:JungleLane)->f32{
        let Some(mut params)=settings.grain else{return 0.0;};
        if let Some(v)=trigger{
            self.reset();
            if !v.is_finite()||v<=0.0{return 0.0;}
            let count=memory.bank_count();
            if count==0{return 0.0;}
            let bank=(lock_param(lock,3,0.5).clamp(0.0,0.999)*count as f32) as usize;
            let Some(sample)=memory.bank(bank) else{return 0.0;};
            if sample.pcm.is_empty(){return 0.0;}
            let region=sample.region.frames(sample.pcm.len());
            let len=region.len();
            let range=if window==SamplerWindow::Off&&!sample.region.loop_enabled&&raw.has_param(4){
                let first=((lock_param(raw,4,0.0).clamp(0.0,0.92)*len as f32) as usize).min(len-1);
                first..len
            }else{window.range(len,lock_param(lock,4,0.0),lock_param(lock,5,0.85))};
            if range.is_empty()||range.end>len{return 0.0;}
            self.bank=Some(bank);self.start=region.start+range.start;self.end=region.start+range.end;
            self.region_start=region.start;self.region_end=region.end;self.pcm_len=sample.pcm.len();
            self.source_rate=sample.c4_rate;
            self.looping=params.anchor_rate==0.0||(window==SamplerWindow::Off&&sample.region.loop_enabled);
        }
        let Some(bank)=self.bank else{return 0.0;};
        let Some(sample)=memory.bank(bank) else{self.reset();return 0.0;};
        if sample.pcm.len()!=self.pcm_len||sample.c4_rate!=self.source_rate||sample.region.frames(sample.pcm.len())!=(self.region_start..self.region_end){
            self.reset();return 0.0;
        }
        let Some(pcm)=sample.pcm.get(self.start..self.end) else{self.reset();return 0.0;};
        params.pitch_ratio=(params.pitch_ratio*pitch_ratio).clamp(0.125,8.0);
        let x=self.grain.step(pcm,self.source_rate,rate,trigger,gate,self.looping,settings.release,params);
        self.effects(x,rate,params.pitch_ratio,settings)
    }
}
pub(crate) fn pitch_ratio(hz:f32)->f32{if hz.is_finite(){(hz/C4_HZ).clamp(0.125,8.0)}else{1.0}}

/// Convenience settings, not measured hardware presets.
impl JungleLane{
    pub fn s1000()->Self{Self{grain:Some(StretchParams::default()),release:GateRelease::Seconds(0.03),
        converter:ConverterModel::Linear16,filter:FilterModel::Bypass}}
    pub fn s950()->Self{Self{converter:ConverterModel::S950{clock_hz:26000.0,tracking:ClockTracking::Downward,carry_error:true},
        filter:FilterModel::Butterworth6{cutoff_hz:9000.0,tracking:ClockTracking::Downward},..Self::s1000()}}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sampler::{ExtendedSample, SampleRegion};
    struct Banks;
    static A:[i16;128]=[8192;128];
    static B:[i16;128]=[-8192;128];
    impl ExtendedMemory for Banks {
        fn bank_count(&self)->usize{2}
        fn bank(&self,bank:usize)->Option<ExtendedSample<'_>>{
            let pcm=match bank{0=>&A[..],1=>&B[..],_=>return None};
            Some(ExtendedSample{pcm,c4_rate:48000.0,region:SampleRegion{loop_enabled:true,..Default::default()}})
        }
    }
    #[test]
    fn bank_and_window_latch_at_trigger_not_at_step_lock_change(){
        let mut voice=JungleVoice::default();
        let mut settings=JungleLane::s1000();
        settings.grain=Some(StretchParams{anchor_rate:0.0,..Default::default()});
        let mut lock=SoundLock::default();
        lock.mask=1<<3;
        lock.values[3]=0.0;
        let a=voice.step(&Banks,48000.0,1.0,&lock,&lock,SamplerWindow::Off,true,Some(1.0),settings);
        assert_eq!(a,0.25);
        lock.values[3]=0.9;
        let b=voice.step(&Banks,48000.0,1.0,&lock,&lock,SamplerWindow::Off,true,None,settings);
        assert_eq!(b,0.25);
        let c=voice.step(&Banks,48000.0,1.0,&lock,&lock,SamplerWindow::Off,true,Some(1.0),settings);
        assert_eq!(c,-0.25);
        assert_eq!(voice.bank,Some(1));
    }
    #[test]
    fn lane_default_is_inactive_and_valid(){
        let lane=JungleLane::default();
        assert!(!lane.active());
        assert!(lane.is_valid());
    }
    #[test]
    fn lane_active_only_when_grain_or_effects_set(){
        assert!(!JungleLane::default().active());
        let mut lane=JungleLane::default();
        lane.converter=ConverterModel::Linear16;
        assert!(lane.active());
        let mut lane=JungleLane::default();
        lane.filter=FilterModel::Butterworth6{cutoff_hz:9000.0,tracking:ClockTracking::Fixed};
        assert!(lane.active());
        let mut lane=JungleLane::default();
        lane.grain=Some(StretchParams::default());
        assert!(lane.active());
    }
    #[test]
    fn lane_valid_grain_boundaries(){
        let mut lane=JungleLane::default();
        lane.grain=Some(StretchParams{algorithm:crate::jungle_stretch::GrainAlgorithm::Cyclic,anchor_rate:0.0,pitch_ratio:0.125,cycle_ms:2.5,overlap:0.05});
        assert!(lane.is_valid());
        lane.grain=Some(StretchParams{algorithm:crate::jungle_stretch::GrainAlgorithm::Cyclic,anchor_rate:2.0,pitch_ratio:8.0,cycle_ms:60.0,overlap:0.5});
        assert!(lane.is_valid());
        for bad in [-0.01,2.01,f32::NAN,f32::INFINITY]{
            let mut lane=JungleLane::default();
            lane.grain=Some(StretchParams{anchor_rate:bad,..Default::default()});
            assert!(!lane.is_valid(),"anchor_rate {bad}");
        }
        for bad in [0.124,8.01,f32::NAN]{
            let mut lane=JungleLane::default();
            lane.grain=Some(StretchParams{pitch_ratio:bad,..Default::default()});
            assert!(!lane.is_valid(),"pitch_ratio {bad}");
        }
        for bad in [2.49,60.01,f32::NAN]{
            let mut lane=JungleLane::default();
            lane.grain=Some(StretchParams{cycle_ms:bad,..Default::default()});
            assert!(!lane.is_valid(),"cycle_ms {bad}");
        }
        for bad in [0.049,0.51,f32::NAN]{
            let mut lane=JungleLane::default();
            lane.grain=Some(StretchParams{overlap:bad,..Default::default()});
            assert!(!lane.is_valid(),"overlap {bad}");
        }
    }
    #[test]
    fn lane_valid_release_boundaries(){
        let mut lane=JungleLane::default();
        lane.release=GateRelease::Seconds(0.0);
        assert!(lane.is_valid());
        lane.release=GateRelease::Seconds(10.0);
        assert!(lane.is_valid());
        for bad in [-0.01,10.01,f32::NAN,f32::INFINITY]{
            let mut lane=JungleLane::default();
            lane.release=GateRelease::Seconds(bad);
            assert!(!lane.is_valid(),"release {bad}");
        }
        lane.release=GateRelease::OneShot;
        assert!(lane.is_valid());
    }
    #[test]
    fn lane_valid_converter_and_filter_boundaries(){
        let mut lane=JungleLane::default();
        lane.converter=ConverterModel::S950{clock_hz:1000.0,tracking:ClockTracking::Fixed,carry_error:false};
        assert!(lane.is_valid());
        lane.converter=ConverterModel::S950{clock_hz:100000.0,tracking:ClockTracking::Fixed,carry_error:false};
        assert!(lane.is_valid());
        for bad in [999.0,100001.0,f32::NAN]{
            let mut lane=JungleLane::default();
            lane.converter=ConverterModel::S950{clock_hz:bad,tracking:ClockTracking::Fixed,carry_error:false};
            assert!(!lane.is_valid(),"clock_hz {bad}");
        }
        lane.converter=ConverterModel::Linear16;
        assert!(lane.is_valid());
        let mut lane=JungleLane::default();
        lane.filter=FilterModel::Butterworth6{cutoff_hz:40.0,tracking:ClockTracking::Fixed};
        assert!(lane.is_valid());
        lane.filter=FilterModel::Butterworth6{cutoff_hz:20000.0,tracking:ClockTracking::Fixed};
        assert!(lane.is_valid());
        for bad in [39.0,20001.0,f32::NAN]{
            let mut lane=JungleLane::default();
            lane.filter=FilterModel::Butterworth6{cutoff_hz:bad,tracking:ClockTracking::Fixed};
            assert!(!lane.is_valid(),"cutoff {bad}");
        }
        lane.filter=FilterModel::Bypass;
        assert!(lane.is_valid());
    }
    #[test]
    fn pitch_ratio_maps_c4_and_clamps_and_handles_non_finite(){
        assert!((pitch_ratio(261.625_58)-1.0).abs()<1e-5);
        assert!((pitch_ratio(0.0)-0.125).abs()<1e-6);
        assert!((pitch_ratio(1e6)-8.0).abs()<1e-6);
        assert!((pitch_ratio(f32::NAN)-1.0).abs()<1e-6);
        assert!((pitch_ratio(f32::INFINITY)-1.0).abs()<1e-6);
    }
    #[test]
    fn voice_step_returns_zero_without_grain(){
        let mut voice=JungleVoice::default();
        let mut settings=JungleLane::default();
        settings.grain=None;
        let lock=SoundLock::default();
        let out=voice.step(&Banks,48000.0,1.0,&lock,&lock,SamplerWindow::Off,true,Some(1.0),settings);
        assert_eq!(out,0.0);
    }
    #[test]
    fn voice_step_returns_zero_for_non_finite_or_non_positive_trigger(){
        let mut voice=JungleVoice::default();
        let settings=JungleLane::s1000();
        let lock=SoundLock::default();
        for trig in [0.0,-1.0,f32::NAN,f32::INFINITY]{
            let out=voice.step(&Banks,48000.0,1.0,&lock,&lock,SamplerWindow::Off,true,Some(trig),settings);
            assert_eq!(out,0.0,"trigger {trig}");
        }
        assert_eq!(voice.bank,None);
    }
    #[test]
    fn voice_step_returns_zero_for_empty_or_missing_bank(){
        struct Empty;
        impl ExtendedMemory for Empty {
            fn bank_count(&self)->usize{1}
            fn bank(&self,_:usize)->Option<ExtendedSample<'_>>{
                Some(ExtendedSample{pcm:&[],c4_rate:48000.0,region:SampleRegion::default()})
            }
        }
        struct NoBanks;
        impl ExtendedMemory for NoBanks {
            fn bank_count(&self)->usize{0}
            fn bank(&self,_:usize)->Option<ExtendedSample<'_>>{None}
        }
        let mut voice=JungleVoice::default();
        let settings=JungleLane::s1000();
        let lock=SoundLock::default();
        assert_eq!(voice.step(&Empty,48000.0,1.0,&lock,&lock,SamplerWindow::Off,true,Some(1.0),settings),0.0);
        assert_eq!(voice.step(&NoBanks,48000.0,1.0,&lock,&lock,SamplerWindow::Off,true,Some(1.0),settings),0.0);
    }
    #[test]
    fn voice_effects_bypass_is_identity_and_deterministic(){
        let mut voice=JungleVoice::default();
        let settings=JungleLane::default();
        let first=voice.effects(0.75,48000.0,1.0,settings);
        let second=voice.effects(0.75,48000.0,1.0,settings);
        assert_eq!(first,0.75);
        assert_eq!(second,0.75);
        let mut fresh=JungleVoice::default();
        assert_eq!(fresh.effects(0.75,48000.0,1.0,settings),first);
    }
    #[test]
    fn voice_effects_reset_restores_fresh_state(){
        let mut voice=JungleVoice::default();
        let mut settings=JungleLane::default();
        settings.converter=ConverterModel::Linear16;
        voice.effects(0.5,48000.0,1.0,settings);
        voice.reset();
        let fresh=voice.effects(0.5,48000.0,1.0,settings);
        let mut fresh_voice=JungleVoice::default();
        let expected=fresh_voice.effects(0.5,48000.0,1.0,settings);
        assert_eq!(fresh,expected);
    }
    #[test]
    fn voice_step_produces_finite_output_and_is_deterministic(){
        let settings=JungleLane::s1000();
        let lock=SoundLock::default();
        let mut voice_a=JungleVoice::default();
        let mut voice_b=JungleVoice::default();
        let mut out_a=0.0;
        let mut out_b=0.0;
        for i in 0..64 {
            let trig=if i==0 {Some(1.0)} else {None};
            let gate=i<40;
            out_a=voice_a.step(&Banks,48000.0,1.0,&lock,&lock,SamplerWindow::Off,gate,trig,settings);
            out_b=voice_b.step(&Banks,48000.0,1.0,&lock,&lock,SamplerWindow::Off,gate,trig,settings);
            assert!(out_a.is_finite()&&out_a.abs()<16.0,"step {i}: {out_a}");
            assert_eq!(out_a,out_b);
        }
        let _=out_a;let _=out_b;
    }
    #[test]
    fn classic_output_effects_can_be_selected_without_grain_playback(){
        let mut voice=JungleVoice::default();
        let mut settings=JungleLane::default();
        assert!(!settings.active());
        assert_eq!(voice.effects(1.25,48000.0,1.0,settings),1.25);
        settings.converter=ConverterModel::S950{clock_hz:24000.0,tracking:ClockTracking::Fixed,carry_error:false};
        assert!(settings.active()&&settings.grain.is_none());
        let first=voice.effects(0.25,48000.0,1.0,settings);
        assert_eq!(first,0.25);
        assert_eq!(voice.effects(0.5,48000.0,1.0,settings),first);
        assert_eq!(voice.effects(0.5,48000.0,1.0,settings),0.5);
    }
}
