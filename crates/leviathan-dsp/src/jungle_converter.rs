// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026 Josiah Lee and Leviathan contributors.

//! Independent sampler-style converters. The S950 clock/DNL are nominal
//! approximations from the submitted patch, not measured hardware values.
use crate::jungle_common::{finite,rate};

/// Nominal clock used by the submitted S950 breakbeat model.
pub const S950_NOMINAL_CLOCK_HZ:f32=26000.0;
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum ClockTracking{#[default]Fixed,Downward}
#[derive(Clone,Copy,Debug,Default,PartialEq)]
pub enum ConverterModel{
    #[default]
    Bypass,
    Linear16,
    S950{clock_hz:f32,tracking:ClockTracking,carry_error:bool},
}
/// Signed 12-bit conversion. Optional centered carry-error approximation.
/// Digital zero remains exactly zero, including with the error enabled.
pub fn quantize_s950_12bit(input:f32,carry_error:bool)->f32{
    let x=finite(input,0.0,-1.0,2047.0/2048.0);
    let n=x*2048.0;
    let code=((n+if n>=0.0{0.5}else{-0.5}) as i32).clamp(-2048,2047);
    let error=if !carry_error||code==0{0.0}else if code<0{-0.16}else{0.16};
    ((code as f32+error)/2048.0).clamp(-1.0,1.0)
}
pub fn quantize_linear16(input:f32)->f32{
    let n=finite(input,0.0,-1.0,32767.0/32768.0)*32768.0;
    ((n+if n>=0.0{0.5}else{-0.5}) as i32).clamp(-32768,32767) as f32/32768.0
}
pub fn tracking_ratio(mode:ClockTracking,pitch_ratio:f32)->f32{
    match mode{ClockTracking::Fixed=>1.0,ClockTracking::Downward=>finite(pitch_ratio,1.0,0.125,8.0).min(1.0)}
}
/// Shared latch timing with independent stereo words. No filter, crossfeed,
/// or implicit normalization. Downward tracking is an explicit choice.
#[derive(Clone,Debug)]
pub struct SamplerConverter{
    model:ConverterModel,phase:f64,held:[f32;2],host_rate:f32,
}
impl Default for SamplerConverter{fn default()->Self{Self::new(ConverterModel::Bypass)}}
impl SamplerConverter{
    pub const fn new(model:ConverterModel)->Self{Self{model,phase:1.0,held:[0.0;2],host_rate:0.0}}
    pub fn reset(&mut self){*self=Self::new(self.model);}
    pub fn set_model(&mut self,model:ConverterModel){if model!=self.model{*self=Self::new(model);}}
    pub fn model(&self)->ConverterModel{self.model}
    pub fn process(&mut self,input:[f32;2],host_rate:f32,pitch_ratio:f32)->[f32;2]{
        let sr=rate(host_rate);
        if self.host_rate!=sr{self.reset();self.host_rate=sr;}
        match self.model{
            ConverterModel::Bypass=>input,
            ConverterModel::Linear16=>input.map(quantize_linear16),
            ConverterModel::S950{clock_hz,tracking,carry_error}=>{
                let hz=(finite(clock_hz,S950_NOMINAL_CLOCK_HZ,1000.0,100000.0)
                    *tracking_ratio(tracking,pitch_ratio)).clamp(1000.0,sr);
                // Latch on the first frame and then only at clock crossings.
                if self.phase>=1.0{
                    self.phase-=1.0;
                    self.held=input.map(|x|quantize_s950_12bit(x,carry_error));
                }
                self.phase+=hz as f64/sr as f64;
                self.held
            }
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn zero_and_words_are_exact(){
        for dnl in [false,true]{
            assert_eq!(quantize_s950_12bit(0.0,dnl),0.0);
            assert_eq!(quantize_s950_12bit(f32::NAN,dnl),0.0);
        }
        assert_eq!(quantize_s950_12bit(1.0,false),2047.0/2048.0);
        assert_eq!(quantize_s950_12bit(-1.0,false),-1.0);
        assert_eq!(quantize_linear16(0.5),0.5);
    }
    #[test]fn latch_is_shared_and_tracking_halves_clock(){
        let count=|tracking|{
            let mut c=SamplerConverter::new(ConverterModel::S950{clock_hz:24000.0,tracking,carry_error:false});
            let mut prev=[-1.0;2];let mut changes=0;
            for i in 0..4800{
                let x=i as f32/8192.0;
                let y=c.process([x,x],48000.0,0.5);
                assert_eq!(y[0],y[1]);if y!=prev{changes+=1;}prev=y;
            }
            changes
        };
        // Input increments less than a 12-bit code per frame; with 2-frame
        // holds some latches repeat codes. Use a large alternating ramp below
        // to verify exact latch timing separately.
        assert!(count(ClockTracking::Downward)<=count(ClockTracking::Fixed));
        let mut c=SamplerConverter::new(ConverterModel::S950{clock_hz:24000.0,tracking:ClockTracking::Downward,carry_error:false});
        assert_eq!(c.process([0.5,0.0],48000.0,0.5),[0.5,0.0]);
        for _ in 0..3{assert_eq!(c.process([0.0,0.5],48000.0,0.5),[0.5,0.0]);}
        assert_eq!(c.process([0.0,0.5],48000.0,0.5),[0.0,0.5]);
        c.set_model(ConverterModel::Bypass);assert_eq!(c.process([1.2,-0.2],48000.0,0.5),[1.2,-0.2]);
    }
}
