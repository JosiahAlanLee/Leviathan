// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026 Josiah Lee and Leviathan contributors.

//! H3000-inspired live dual-delay pitch splicing. No stored sample is needed.
//! A caller-provided stereo ring is allocated outside the audio callback.
//! This is a time-domain approximation, not an H3000 ROM reproduction.
use crate::jungle_common::{finite,rate,sample,hann};
#[derive(Clone,Copy,Debug,PartialEq)]
pub struct SpliceParams{
    pub pitch_ratio:f32,
    pub cycle_ms:f32,
}
impl Default for SpliceParams{fn default()->Self{Self{pitch_ratio:1.0,cycle_ms:18.0}}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum SpliceError{InsufficientHistory{required:usize,provided:usize}}
/// Fixed memory state; delay history is supplied separately.
#[derive(Clone,Debug)]
pub struct LiveSplice{
    pos:usize,valid:usize,len:usize,phase:f64,cycle:f64,host_rate:f32,
    pitch:[f32;2],
}
impl Default for LiveSplice{fn default()->Self{Self::new()}}
impl LiveSplice{
    pub const fn new()->Self{Self{pos:0,valid:0,len:0,phase:0.0,cycle:0.0,host_rate:0.0,pitch:[1.0;2]}}
    pub fn reset(&mut self){*self=Self::new();}
    fn cycle_frames(host_rate:f32,cycle_ms:f32)->f64{
        (rate(host_rate) as f64*finite(cycle_ms,18.0,2.5,60.0) as f64*0.001).max(24.0)
    }
    /// Capacity supports any pitch in 0.125..=8 during CV modulation.
    /// Caller can allocate this many stereo frames once, before playback.
    pub fn required_frames(host_rate:f32,cycle_ms:f32)->usize{
        (7.0*Self::cycle_frames(host_rate,cycle_ms)) as usize+4
    }
    fn at(&self,history:&[[f32;2]],age:usize)->[f32;2]{
        if age>=self.valid{return [0.0;2];}
        history[(self.pos+self.len-age)%self.len]
    }
    fn tap(&self,history:&[[f32;2]],phase:f64,pitch:f32)->[f32;2]{
        // For an upward shift delay decreases by ratio-1 each sample.
        // For a downward shift delay increases by 1-ratio.
        let r=pitch as f64;
        let delay=1.0+if r>=1.0{(r-1.0)*(1.0-phase)*self.cycle}else{(1.0-r)*phase*self.cycle};
        let age=delay as usize;
        let frac=(delay-age as f64) as f32;
        let a=self.at(history,age);let b=self.at(history,age+1);
        core::array::from_fn(|i|a[i]+(b[i]-a[i])*frac)
    }
    /// One frame of live stereo pitch shifting. The same ring must be used
    /// for the stream's lifetime. A new buffer requires reset; stale samples
    /// are never read after reset. Cycle/rate changes reset the delay history;
    /// pitch changes are latched per head at its zero-weight splice boundary.
    /// At unity the wet path has one host frame of delay.
    pub fn process(&mut self,input:[f32;2],host_rate:f32,params:SpliceParams,
        history:&mut [[f32;2]])->Result<[f32;2],SpliceError>{
        let sr=rate(host_rate);let cycle=Self::cycle_frames(sr,params.cycle_ms);
        let target=finite(params.pitch_ratio,1.0,0.125,8.0);
        let required=Self::required_frames(sr,params.cycle_ms);
        if history.len()<required{return Err(SpliceError::InsufficientHistory{required,provided:history.len()});}
        if self.host_rate!=sr||self.cycle!=cycle||self.len!=history.len(){
            self.reset();self.host_rate=sr;self.cycle=cycle;self.len=history.len();self.pitch=[target;2];
        }
        history[self.pos]=input.map(sample);
        self.valid=(self.valid+1).min(self.len);
        let p0=self.phase;let p1=if p0>=0.5{p0-0.5}else{p0+0.5};
        let a=self.tap(history,p0,self.pitch[0]);let b=self.tap(history,p1,self.pitch[1]);
        let w=hann(p0);
        let out=core::array::from_fn(|i|b[i]+(a[i]-b[i])*w);
        self.phase+=1.0/self.cycle;
        if p0<0.5&&self.phase>=0.5{self.pitch[1]=target;}
        if self.phase>=1.0{self.phase-=1.0;self.pitch[0]=target;}
        self.pos=(self.pos+1)%self.len;
        Ok(out)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn unity_delay_stereo_independence_and_reset(){
        let p=SpliceParams::default();let mut s=LiveSplice::new();
        let mut ring=std::vec![[0.9,-0.9];LiveSplice::required_frames(48000.0,p.cycle_ms)];
        assert_eq!(s.process([0.5,-0.25],48000.0,p,&mut ring).unwrap(),[0.0;2]);
        assert_eq!(s.process([0.0;2],48000.0,p,&mut ring).unwrap(),[0.5,-0.25]);
        s.reset();assert_eq!(s.process([0.0;2],48000.0,p,&mut ring).unwrap(),[0.0;2]);
        assert!(matches!(s.process([0.0;2],48000.0,p,&mut []),Err(SpliceError::InsufficientHistory{..})));
    }
    #[test]fn live_splice_shifts_a_tone_and_preserves_channel_symmetry(){
        let p=SpliceParams{pitch_ratio:1.5,cycle_ms:20.0};
        let mut s=LiveSplice::new();let mut ring=std::vec![[0.0;2];LiveSplice::required_frames(48000.0,p.cycle_ms)];
        let mut fundamental=[0.0f64;2];let mut shifted=[0.0f64;2];
        for i in 0..24000{
            let t=i as f64/48000.0;
            let x=(core::f64::consts::TAU*200.0*t).sin() as f32*0.5;
            let y=s.process([x,x],48000.0,p,&mut ring).unwrap();
            assert_eq!(y[0],y[1]);assert!(y[0].is_finite());
            if i>=4800{
                for (freq,mag) in [(200.0,&mut fundamental),(300.0,&mut shifted)]{
                    let a=core::f64::consts::TAU*freq*t;
                    mag[0]+=y[0] as f64*a.cos();mag[1]+=y[0] as f64*a.sin();
                }
            }
        }
        let e=|z:[f64;2]|z[0]*z[0]+z[1]*z[1];
        assert!(e(shifted)>16.0*e(fundamental));
        assert!(e(shifted)>10000.0);
    }
    #[test]fn insufficient_history_reports_required_and_provided(){
        let p=SpliceParams::default();
        let mut s=LiveSplice::new();
        let mut tiny=std::vec![[0.0;2];4];
        let required=LiveSplice::required_frames(48000.0,p.cycle_ms);
        assert!(required>4);
        match s.process([0.0;2],48000.0,p,&mut tiny){
            Err(SpliceError::InsufficientHistory{required:r,provided:pv})=>{assert_eq!(r,required);assert_eq!(pv,4);}
            other=>panic!("expected InsufficientHistory, got {:?}",other),
        }
        match s.process([0.0;2],48000.0,p,&mut []){
            Err(SpliceError::InsufficientHistory{required:r,provided:pv})=>{assert_eq!(r,required);assert_eq!(pv,0);}
            other=>panic!("expected InsufficientHistory, got {:?}",other),
        }
    }
    #[test]fn required_frames_matches_documented_formula(){
        // cycle_frames = rate * cycle_ms * 0.001, clamped to >=24.
        assert_eq!(LiveSplice::required_frames(48000.0,18.0),7*864+4);
        // Minimum cycle_ms is 2.5 -> 120 frames at 48000? no: 48000*0.0025=120, still >24
        assert_eq!(LiveSplice::required_frames(48000.0,2.5),7*120+4);
        // Floor of 24 frames applies when rate*cycle_ms*0.001 < 24.
        assert_eq!(LiveSplice::required_frames(8000.0,2.5),7*24+4);
        // Non-finite host rate falls back to 48000 Hz.
        assert_eq!(LiveSplice::required_frames(f32::NAN,18.0),LiveSplice::required_frames(48000.0,18.0));
    }
    #[test]fn non_finite_and_out_of_range_params_are_clamped(){
        let mut s=LiveSplice::new();
        let mut ring=std::vec![[0.0;2];LiveSplice::required_frames(48000.0,18.0)];
        let out=s.process([0.5;2],f32::NAN,SpliceParams{pitch_ratio:f32::NAN,cycle_ms:f32::INFINITY},&mut ring).unwrap();
        assert!(out.iter().all(|v|v.is_finite()));
        // Extreme pitch/cycle values still produce finite output.
        for (pitch,cycle) in [(f32::INFINITY,f32::INFINITY),(-100.0,0.0),(100.0,1000.0),(0.0,0.0)]{
            let mut s2=LiveSplice::new();
            let mut ring2=std::vec![[0.0;2];LiveSplice::required_frames(48000.0,60.0)];
            let out=s2.process([0.25,0.25],48000.0,SpliceParams{pitch_ratio:pitch,cycle_ms:cycle},&mut ring2).unwrap();
            assert!(out.iter().all(|v|v.is_finite()));
        }
    }
    #[test]fn non_finite_input_samples_are_sanitized_into_ring(){
        let p=SpliceParams::default();
        let mut s=LiveSplice::new();
        let mut ring=std::vec![[0.0;2];LiveSplice::required_frames(48000.0,p.cycle_ms)];
        let out=s.process([f32::NAN,f32::INFINITY],48000.0,p,&mut ring).unwrap();
        assert!(out.iter().all(|v|v.is_finite()));
        // Input is clamped through sample() before being stored in the ring.
        assert_eq!(ring[0],[0.0;2]);
    }
    #[test]fn output_is_finite_and_bounded_over_long_stream(){
        let p=SpliceParams{pitch_ratio:4.0,cycle_ms:30.0};
        let mut s=LiveSplice::new();
        let mut ring=std::vec![[0.0;2];LiveSplice::required_frames(48000.0,p.cycle_ms)];
        for i in 0..12000{
            let x=(i as f32*0.37).sin()*8.0;
            let out=s.process([x,-x],48000.0,p,&mut ring).unwrap();
            assert!(out.iter().all(|v|v.is_finite()));
            assert!(out.iter().all(|v|v.abs()<=8.0+1e-3));
        }
    }
    #[test]fn identical_inputs_give_identical_outputs(){
        let p=SpliceParams{pitch_ratio:1.75,cycle_ms:25.0};
        let mut a=LiveSplice::new();let mut b=LiveSplice::new();
        let mut ring_a=std::vec![[0.0;2];LiveSplice::required_frames(44100.0,p.cycle_ms)];
        let mut ring_b=ring_a.clone();
        for i in 0..6000{
            let x=((i%997) as f32/997.0*2.0-1.0)*0.7;
            let oa=a.process([x,-x],44100.0,p,&mut ring_a).unwrap();
            let ob=b.process([x,-x],44100.0,p,&mut ring_b).unwrap();
            assert_eq!(oa,ob);
        }
    }
    #[test]fn reset_restores_fresh_state_and_zero_output(){
        let p=SpliceParams{pitch_ratio:2.0,cycle_ms:15.0};
        let mut s=LiveSplice::new();
        let mut ring=std::vec![[0.0;2];LiveSplice::required_frames(48000.0,p.cycle_ms)];
        for i in 0..500{let x=(i%97) as f32/97.0-0.5;s.process([x,x],48000.0,p,&mut ring).unwrap();}
        s.reset();
        assert_eq!(s.phase,0.0);
        let out=s.process([0.5;2],48000.0,p,&mut ring).unwrap();
        assert_eq!(out,[0.0;2]);
    }
    #[test]fn phase_stays_within_unit_cycle_and_pitch_is_latched(){
        let p=SpliceParams{pitch_ratio:3.0,cycle_ms:18.0};
        let mut s=LiveSplice::new();
        let mut ring=std::vec![[0.0;2];LiveSplice::required_frames(48000.0,p.cycle_ms)];
        for _ in 0..5000{
            s.process([0.1,0.1],48000.0,p,&mut ring).unwrap();
            assert!(s.phase>=0.0&&s.phase<1.0);
            assert!(s.pitch.iter().all(|v|v.is_finite()&&*v>=0.125&&*v<=8.0));
        }
    }
    #[test]fn changing_history_len_or_cycle_resets_internal_state(){
        let p=SpliceParams::default();
        let mut s=LiveSplice::new();
        let mut ring=std::vec![[0.0;2];LiveSplice::required_frames(48000.0,30.0)];
        for _ in 0..100{s.process([0.25,0.25],48000.0,p,&mut ring).unwrap();}
        assert_ne!(s.valid,0);
        // Same ring, different cycle_ms -> state reset, no error.
        let out=s.process([0.25,0.25],48000.0,SpliceParams{pitch_ratio:1.5,cycle_ms:30.0},&mut ring).unwrap();
        assert!(out.iter().all(|v|v.is_finite()));
        assert_eq!(s.cycle,LiveSplice::cycle_frames(48000.0,30.0));
        // Different ring length -> state reset, no error.
        let mut bigger=std::vec![[0.0;2];ring.len()+16];
        let out=s.process([0.25,0.25],48000.0,SpliceParams{pitch_ratio:1.5,cycle_ms:30.0},&mut bigger).unwrap();
        assert!(out.iter().all(|v|v.is_finite()));
        assert_eq!(s.len,bigger.len());
    }
    #[test]fn at_unity_pitch_wet_path_has_one_host_frame_of_delay(){
        let p=SpliceParams::default(); // unity pitch, 18 ms cycle
        let mut s=LiveSplice::new();
        let mut ring=std::vec![[0.0;2];LiveSplice::required_frames(48000.0,p.cycle_ms)];
        s.process([0.3,-0.3],48000.0,p,&mut ring).unwrap();
        let out=s.process([0.0,0.0],48000.0,p,&mut ring).unwrap();
        // One frame of delay: the first input appears on the second frame.
        assert!((out[0]-0.3).abs()<1e-3);
        assert!((out[1]+0.3).abs()<1e-3);
    }
}
