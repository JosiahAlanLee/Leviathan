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
    /// Scalar S950 clock edits preserve the latch phase and held converter word.
    /// Changing converter topology still starts a new converter state.
    pub fn set_model(&mut self,model:ConverterModel){
        if core::mem::discriminant(&model)!=core::mem::discriminant(&self.model){
            *self=Self::new(model);
        }else{self.model=model;}
    }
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
    #[test] fn quantize_linear16_rounds_and_clamps(){
        assert_eq!(quantize_linear16(0.0),0.0);
        assert_eq!(quantize_linear16(1.0),32767.0/32768.0);
        assert_eq!(quantize_linear16(-1.0),-1.0);
        assert_eq!(quantize_linear16(f32::NAN),0.0);
        assert_eq!(quantize_linear16(f32::INFINITY),0.0);
        assert_eq!(quantize_linear16(-f32::INFINITY),0.0);
        assert_eq!(quantize_linear16(2.0),32767.0/32768.0);
        assert_eq!(quantize_linear16(-2.0),-1.0);
    }
    #[test] fn quantize_s950_rounds_half_away_from_zero(){
        // n = 0.5 → code 1
        assert_eq!(quantize_s950_12bit(0.5/2048.0,false),1.0/2048.0);
        // n = -0.5 → code -1
        assert_eq!(quantize_s950_12bit(-0.5/2048.0,false),-1.0/2048.0);
        // n = 0.25 → code 0 (error disabled and zero-code rule both give exact zero)
        assert_eq!(quantize_s950_12bit(0.25/2048.0,false),0.0);
        assert_eq!(quantize_s950_12bit(0.1/2048.0,true),0.0);
        // out-of-range inputs clamp to full scale
        assert_eq!(quantize_s950_12bit(2.0,false),2047.0/2048.0);
        assert_eq!(quantize_s950_12bit(-2.0,false),-1.0);
        assert_eq!(quantize_s950_12bit(f32::NAN,true),0.0);
        assert_eq!(quantize_s950_12bit(f32::INFINITY,true),0.0);
        // carry error: positive codes get +0.16, negative codes get -0.16
        assert_eq!(quantize_s950_12bit(0.5,true),(1024.0+0.16)/2048.0);
        assert_eq!(quantize_s950_12bit(-0.5,true),(-1024.0-0.16)/2048.0);
    }
    #[test] fn tracking_ratio_fixed_and_downward(){
        assert_eq!(tracking_ratio(ClockTracking::Fixed,0.5),1.0);
        assert_eq!(tracking_ratio(ClockTracking::Fixed,2.0),1.0);
        assert_eq!(tracking_ratio(ClockTracking::Downward,0.5),0.5);
        // out-of-range pitch ratios clamp to [0.125,1.0]
        assert_eq!(tracking_ratio(ClockTracking::Downward,0.01),0.125);
        assert_eq!(tracking_ratio(ClockTracking::Downward,4.0),1.0);
        assert_eq!(tracking_ratio(ClockTracking::Downward,8.0),1.0);
        assert_eq!(tracking_ratio(ClockTracking::Downward,f32::NAN),1.0);
        assert_eq!(tracking_ratio(ClockTracking::Downward,f32::INFINITY),1.0);
        assert_eq!(tracking_ratio(ClockTracking::Downward,f32::NEG_INFINITY),1.0);
    }
    #[test] fn default_converter_is_bypass(){
        assert_eq!(SamplerConverter::default().model(),ConverterModel::Bypass);
    }
    #[test] fn bypass_model_passes_through_unchanged(){
        let mut c=SamplerConverter::new(ConverterModel::Bypass);
        assert_eq!(c.process([1.2,-0.2],48000.0,0.5),[1.2,-0.2]);
        // host-rate changes do not alter bypass output
        assert_eq!(c.process([0.3,0.4],44100.0,0.5),[0.3,0.4]);
    }
    #[test] fn linear16_model_quantizes_each_channel(){
        let mut c=SamplerConverter::new(ConverterModel::Linear16);
        assert_eq!(c.process([0.5,-0.5],48000.0,1.0),[0.5,-0.5]);
        assert_eq!(c.process([1.2,-1.2],48000.0,1.0),[32767.0/32768.0,-1.0]);
        assert_eq!(c.model(),ConverterModel::Linear16);
    }
    #[test] fn s950_zero_input_stays_zero(){
        let mut c=SamplerConverter::new(ConverterModel::S950{clock_hz:24000.0,tracking:ClockTracking::Fixed,carry_error:true});
        assert_eq!(c.process([0.0,0.0],48000.0,1.0),[0.0,0.0]);
    }
    #[test] fn s950_latch_repeats_codes_within_clock_window(){
        let mut c=SamplerConverter::new(ConverterModel::S950{clock_hz:1000.0,tracking:ClockTracking::Fixed,carry_error:false});
        let first=c.process([0.5,0.5],48000.0,1.0);
        assert_eq!(first,[0.5,0.5]);
        // 1000 Hz at 48000 sr → hz/sr ≈ 0.0208; latch should hold for ~48 frames
        for _ in 0..40{
            assert_eq!(c.process([0.0,0.0],48000.0,1.0),[0.5,0.5]);
        }
    }
    #[test] fn s950_latches_again_after_clock_crossing(){
        let mut c=SamplerConverter::new(ConverterModel::S950{clock_hz:24000.0,tracking:ClockTracking::Fixed,carry_error:false});
        assert_eq!(c.process([0.5,0.5],48000.0,1.0),[0.5,0.5]);
        // 24000/48000 = 0.5 per frame → latches every other frame
        assert_eq!(c.process([0.0,0.0],48000.0,1.0),[0.5,0.5]);
        assert_eq!(c.process([0.0,0.0],48000.0,1.0),[0.0,0.0]);
    }
    #[test] fn host_rate_change_resets_converter(){
        let model=ConverterModel::S950{clock_hz:24000.0,tracking:ClockTracking::Fixed,carry_error:false};
        let mut c=SamplerConverter::new(model);
        assert_eq!(c.process([0.5,0.5],48000.0,1.0),[0.5,0.5]);
        // rate change forces reset → first frame latches the new input
        assert_eq!(c.process([0.25,0.25],96000.0,1.0),[0.25,0.25]);
    }
    #[test] fn reset_restores_initial_state(){
        let mut c=SamplerConverter::new(ConverterModel::S950{clock_hz:24000.0,tracking:ClockTracking::Fixed,carry_error:false});
        for _ in 0..10{let _=c.process([0.5,0.5],48000.0,1.0);}
        c.reset();
        assert_eq!(c.process([0.75,0.75],48000.0,1.0),[0.75,0.75]);
    }
    #[test] fn set_model_same_model_preserves_state(){
        let mut c=SamplerConverter::new(ConverterModel::S950{clock_hz:24000.0,tracking:ClockTracking::Fixed,carry_error:false});
        let _=c.process([0.5,0.5],48000.0,1.0);
        c.set_model(ConverterModel::S950{clock_hz:24000.0,tracking:ClockTracking::Fixed,carry_error:false});
        // state preserved: no latch this frame, old held value repeats
        assert_eq!(c.process([0.0,0.0],48000.0,1.0),[0.5,0.5]);
    }
    #[test] fn set_model_new_model_resets_state(){
        let mut c=SamplerConverter::new(ConverterModel::S950{clock_hz:24000.0,tracking:ClockTracking::Fixed,carry_error:false});
        let _=c.process([0.5,0.5],48000.0,1.0);
        c.set_model(ConverterModel::Linear16);
        assert_eq!(c.model(),ConverterModel::Linear16);
        // reset happened: process now quantizes linearly
        assert_eq!(c.process([0.25,0.25],48000.0,1.0),[0.25,0.25]);
    }
    #[test] fn s950_output_stays_finite_and_bounded(){
        let mut c=SamplerConverter::new(ConverterModel::S950{clock_hz:f32::NAN,tracking:ClockTracking::Downward,carry_error:true});
        for i in 0..200{
            let x=(i as f32/50.0)-2.0;
            let out=c.process([x,-x],48000.0,2.0);
            for v in out{assert!(v.is_finite());assert!(v>=-1.0&&v<=1.0);}
        }
    }
    #[test] fn host_rate_zero_is_clamped_without_panic(){
        let mut c=SamplerConverter::new(ConverterModel::S950{clock_hz:1000.0,tracking:ClockTracking::Fixed,carry_error:false});
        let out=c.process([0.5,0.5],0.0,1.0);
        assert!(out[0].is_finite());
    }
    #[test] fn determinism_same_inputs_same_outputs(){
        let model=ConverterModel::S950{clock_hz:24000.0,tracking:ClockTracking::Downward,carry_error:true};
        let run=||{
            let mut c=SamplerConverter::new(model);
            let mut out=std::vec::Vec::new();
            for i in 0..500{
                let x=((i*7919)%1000) as f32/1000.0*2.0-1.0;
                out.push(c.process([x,x*0.5],48000.0,0.7));
            }
            out
        };
        assert_eq!(run(),run());
    }
    #[test]
    fn scalar_clock_change_keeps_the_existing_latch_phase() {
        let model = ConverterModel::S950 { clock_hz: 12000.0, tracking: ClockTracking::Fixed, carry_error: false };
        let mut converter = SamplerConverter::new(model);
        let held = converter.process([0.5; 2], 48000.0, 1.0);
        converter.set_model(ConverterModel::S950 { clock_hz: 16000.0, tracking: ClockTracking::Fixed, carry_error: false });
        assert_eq!(converter.process([-0.5; 2], 48000.0, 1.0), held);
        assert_eq!(converter.process([-0.5; 2], 48000.0, 1.0), held);
        // Eventually it reaches the new clock edge; changing the clock is audible.
        converter.process([-0.5; 2], 48000.0, 1.0);
        assert!(converter.process([-0.5; 2], 48000.0, 1.0)[0] < 0.0);
    }

}
