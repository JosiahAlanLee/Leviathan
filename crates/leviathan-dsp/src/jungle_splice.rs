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
}
