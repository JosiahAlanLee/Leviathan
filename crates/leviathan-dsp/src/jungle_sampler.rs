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
