// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026 Josiah Lee and Leviathan contributors.

//! Independent six-pole Butterworth tracking filter. The nominal MF6-50
//! topology follows the submitted model, not measured S950 circuitry.
use crate::{jungle_common::{finite,rate,sample},jungle_converter::{ClockTracking,tracking_ratio},voice::{approach,sine,cosine,StateVariable}};
const DAMPING:[f32;3]=[1.9318517,1.4142135,0.5176381];
#[derive(Clone,Debug,Default)]
pub struct Butterworth6{stages:[StateVariable;3]}
impl Butterworth6{
    pub fn new()->Self{Self::default()}
    pub fn reset(&mut self){*self=Self::default();}
    pub fn process(&mut self,input:f32,cutoff_hz:f32,host_rate:f32)->f32{
        let sr=rate(host_rate);
        let fc=finite(cutoff_hz,9000.0,40.0,0.46*sr);
        let phase=fc/(2.0*sr);
        let g=(sine(phase)/cosine(phase).max(1e-5)).clamp(1e-5,32.0);
        let mut x=sample(input);
        for (stage,damping) in self.stages.iter_mut().zip(DAMPING){
            x=stage.step(x,g,damping,0.0).low;
        }
        x
    }
}
#[derive(Clone,Copy,Debug,Default,PartialEq)]
pub enum FilterModel{
    #[default]
    Bypass,
    Butterworth6{cutoff_hz:f32,tracking:ClockTracking},
}
#[derive(Clone,Debug)]
pub struct TrackingFilter{
    model:FilterModel,channels:[Butterworth6;2],cutoff:f32,host_rate:f32,
}
impl Default for TrackingFilter{fn default()->Self{Self::new(FilterModel::Bypass)}}
impl TrackingFilter{
    pub fn new(model:FilterModel)->Self{Self{model,channels:Default::default(),cutoff:0.0,host_rate:0.0}}
    pub fn reset(&mut self){*self=Self::new(self.model);}
    pub fn set_model(&mut self,model:FilterModel){
        if matches!(self.model,FilterModel::Bypass)!=matches!(model,FilterModel::Bypass){
            *self=Self::new(model);
        }else{self.model=model;}
    }
    pub fn model(&self)->FilterModel{self.model}
    pub fn process(&mut self,input:[f32;2],host_rate:f32,pitch_ratio:f32)->[f32;2]{
        let sr=rate(host_rate);
        if self.host_rate!=sr{self.reset();self.host_rate=sr;}
        let FilterModel::Butterworth6{cutoff_hz,tracking}=self.model else{return input;};
        let target=(finite(cutoff_hz,9000.0,40.0,20000.0)*tracking_ratio(tracking,pitch_ratio)).clamp(40.0,0.46*sr);
        self.cutoff=if self.cutoff<=0.0{target}else{approach(self.cutoff,target,0.005,sr)};
        core::array::from_fn(|i|self.channels[i].process(input[i],self.cutoff,sr))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn six_pole_response(){
        let gain=|freq:f32|{
            let sr=48000.0;let mut f=Butterworth6::new();let mut energy=0.0;
            for i in 0..4800{
                let x=(core::f32::consts::TAU*freq*i as f32/sr).sin();
                let y=f.process(x,3000.0,sr);
                if i>=1200{energy+=y*y;}
            }
            10.0*(energy/1800.0).log10()
        };
        assert!(gain(300.0).abs()<0.08);
        assert!((gain(3000.0)+3.01).abs()<0.35);
        // Bilinear frequency warping at 48 kHz gives approximately -38 dB.
        assert!((-43.0..=-35.5).contains(&gain(6000.0)));
    }
    #[test]fn tracking_is_separate_and_stereo_has_no_leakage(){
        let mut f=TrackingFilter::new(FilterModel::Butterworth6{cutoff_hz:9000.0,tracking:ClockTracking::Downward});
        for i in 0..2000{
            let x=if i%2==0{0.5}else{-0.5};
            let y=f.process([x,0.0],48000.0,0.5);
            assert!(y[0].is_finite());assert_eq!(y[1],0.0);
        }
        assert_eq!(f.cutoff,4500.0);
        f.set_model(FilterModel::Bypass);assert_eq!(f.process([1.3,-0.5],48000.0,1.0),[1.3,-0.5]);
        f.set_model(FilterModel::Butterworth6{cutoff_hz:f32::NAN,tracking:ClockTracking::Fixed});
        assert_eq!(f.process([0.0;2],f32::NAN,f32::NAN),[0.0;2]);
    }
}
