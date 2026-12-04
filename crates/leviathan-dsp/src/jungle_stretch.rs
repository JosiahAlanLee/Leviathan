// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026 Josiah Lee and Leviathan contributors.

//! Allocation-free sample-backed cyclic and quadrature grain playback.
//! Adapted from the submitted Jungle.rs prototype. These are deliberately
//! artifact-producing algorithms, not transparent stretching or measured ROM
//! reproductions. Conversion and filtering are independent downstream nodes.
use crate::{jungle_common::{finite,rate,read_pcm,wrap,hann},voice::approach};

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum GrainAlgorithm {
    #[default]
    Cyclic,
    /// Sample-backed counterpart to the live pitch splicer.
    Quadrature,
}
#[derive(Clone,Copy,Debug,PartialEq)]
pub struct StretchParams{
    pub algorithm:GrainAlgorithm,
    /// Source traversal speed relative to original duration. Zero freezes.
    pub anchor_rate:f32,
    pub pitch_ratio:f32,
    pub cycle_ms:f32,
    pub overlap:f32,
}
impl Default for StretchParams{
    fn default()->Self{Self{algorithm:GrainAlgorithm::Cyclic,anchor_rate:0.30,pitch_ratio:1.0,cycle_ms:10.5,overlap:0.22}}
}
#[derive(Clone,Copy,Debug,Default,PartialEq)]
pub enum GateRelease{
    /// Explicit historical sampler one-shot behavior.
    #[default]
    OneShot,
    /// Finite release in seconds, zero is an immediate stop.
    Seconds(f32),
}
#[derive(Clone,Debug)]
pub struct GrainPlayer{
    anchor:f64,chunk:f64,head:[f64;2],phase:f64,pending_source:f64,
    pitch:f32,speed:f32,env:f32,gain:f32,release_step:f32,elapsed:u32,
    source_len:usize,source_rate:f32,host_rate:f32,looping:bool,
    algorithm:GrainAlgorithm,active:bool,prior:bool,releasing:bool,
}
impl Default for GrainPlayer{fn default()->Self{Self::new()}}
impl GrainPlayer{
    pub const fn new()->Self{
        Self{anchor:0.0,chunk:0.0,head:[0.0;2],phase:0.0,pending_source:0.0,
            pitch:1.0,speed:1.0,env:0.0,gain:0.0,release_step:0.0,elapsed:0,source_len:0,
            source_rate:0.0,host_rate:0.0,looping:false,algorithm:GrainAlgorithm::Cyclic,
            active:false,prior:false,releasing:false}
    }
    pub fn reset(&mut self){*self=Self::new();}
    pub fn is_finished(&self)->bool{!self.active}
    /// Unwrapped source position (in source frames). Only wrapped for reads.
    pub fn anchor_position(&self)->f64{self.anchor}
    /// Caller retains the same sample/region for the note's lifetime;
    /// changing sample content or region requires an explicit retrigger.
    /// Loop selection is latched on trigger and not affected by gate-off.
    #[allow(clippy::too_many_arguments)]
    pub fn step(&mut self,pcm:&[i16],source_rate:f32,host_rate:f32,trigger:Option<f32>,
        gate:bool,looping:bool,release:GateRelease,params:StretchParams)->f32{
        let sr=rate(host_rate);
        let source=finite(source_rate,48000.0,500.0,384000.0);
        let pitch=finite(params.pitch_ratio,1.0,0.125,8.0);
        let speed=finite(params.anchor_rate,0.30,0.0,2.0);
        let ms=finite(params.cycle_ms,10.5,2.5,60.0);
        let overlap=finite(params.overlap,0.22,0.05,0.5) as f64;
        if pcm.is_empty(){self.reset();return 0.0;}
        if let Some(v)=trigger{
            self.reset();
            if !v.is_finite()||v<=0.0{return 0.0;}
            self.active=true;self.env=1.0;self.gain=v.min(1.5);self.pitch=pitch;self.speed=speed;
            self.source_len=pcm.len();self.source_rate=source;self.host_rate=sr;
            self.looping=looping;self.algorithm=params.algorithm;
        }
        if !self.active{return 0.0;}
        // Do not silently reinterpret active read heads when the source or
        // sample rate changes. Explicit retrigger is the discontinuity boundary.
        if self.source_len!=pcm.len()||self.source_rate!=source||self.host_rate!=sr||self.algorithm!=params.algorithm{
            self.reset();return 0.0;
        }
        if !gate&&!self.releasing{
            if let GateRelease::Seconds(s)=release{
                let seconds=finite(s,0.02,0.0,10.0);
                if seconds==0.0{self.active=false;return 0.0;}
                self.releasing=true;
                self.release_step=1.0/(seconds*sr).max(1.0);
            }
        }
        if self.releasing{
            // Latch release time at key-off; changing the gate or controls
            // during the tail cannot resurrect a released grain.
            self.env=(self.env-self.release_step).max(0.0);
            if self.env<=1e-6{self.active=false;return 0.0;}
        }
        self.pitch=approach(self.pitch,pitch,0.006,sr);
        self.speed=approach(self.speed,speed,0.006,sr);
        let base=source as f64/sr as f64;
        let delta=base*self.pitch as f64;
        let anchor_step=base*self.speed as f64;
        let cycle=(ms as f64*0.001*sr as f64).max(24.0);
        let inc=1.0/cycle;
        let phase=self.phase;
        let value=match self.algorithm{
            GrainAlgorithm::Cyclic=>{
                let curr=read_pcm(pcm,self.head[0],self.looping);
                if self.prior&&phase<overlap{
                    let w=hann(0.5*phase/overlap);
                    let prev=read_pcm(pcm,self.head[1],self.looping);
                    prev+(curr-prev)*w
                }else{curr}
            }
            GrainAlgorithm::Quadrature=>{
                let w=hann(phase);
                let curr=read_pcm(pcm,self.head[0],self.looping);
                let prev=read_pcm(pcm,self.head[1],self.looping);
                prev+(curr-prev)*w
            }
        };
        self.anchor+=anchor_step;
        if self.algorithm==GrainAlgorithm::Cyclic{self.pending_source+=anchor_step;}
        self.head[0]+=delta;self.head[1]+=delta;
        self.phase+=inc;
        match self.algorithm{
            GrainAlgorithm::Cyclic=>{
                if self.phase>=1.0{
                    self.phase-=1.0;
                    self.head[1]=self.head[0];self.prior=true;
                    // Use the exact fractional overshoot, not the rounded-up
                    // host tick, to keep the cycle's temporal grid stable.
                    let span=delta*cycle;
                    // Accumulate real source distance, including modulation.
                    // Quantize it at the boundary using the current grain
                    // span. Do not reinterpret earlier ratios as distances.
                    let boundary_distance=(self.pending_source-self.phase*cycle*anchor_step).max(0.0);
                    let count=if self.speed==0.0{0}else{((boundary_distance/span)+1e-10) as u32};
                    let moved=count as f64*span;
                    self.pending_source=(self.pending_source-moved).max(0.0);
                    self.chunk+=moved;
                    self.head[0]=self.chunk+self.phase*span;
                }
            }
            GrainAlgorithm::Quadrature=>{
                let lead=(delta-anchor_step).max(0.0)*cycle;
                if phase<0.5&&self.phase>=0.5{
                    self.head[1]=self.anchor-lead;
                }
                if self.phase>=1.0{
                    self.phase-=1.0;self.head[0]=self.anchor-lead;
                }
            }
        }
        let len=pcm.len() as f64;
        if self.looping{
            // Keep read-head and chunk arithmetic bounded on long freezes.
            self.head=self.head.map(|p|wrap(p,len));self.chunk=wrap(self.chunk,len);
        }
        self.elapsed=self.elapsed.saturating_add(1);
        let edge=if self.looping{1.0}else{
            let fade=(0.002*sr as f64).max(1.0);
            let start=(self.elapsed as f64/fade).min(1.0);
            // A frozen anchor at the start must not be faded to silence.
            let end=if anchor_step>0.0{((len-self.anchor)/(anchor_step*fade)).clamp(0.0,1.0)}else{1.0};
            start.min(end) as f32
        };
        if !self.looping&&self.anchor>=len{self.active=false;}
        value*self.gain*self.env*edge
    }
}
const _:()=assert!(core::mem::size_of::<GrainPlayer>()<=128);

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn exact_transport_duration_and_freeze_release(){
        let pcm=[8192i16;4800];
        let mut v=GrainPlayer::new();
        let p=StretchParams{anchor_rate:0.25,..Default::default()};
        for i in 0..19200{
            v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,false,GateRelease::OneShot,p);
            assert_eq!(v.is_finished(),i==19199);
        }
        assert_eq!(v.anchor_position(),4800.0);
        let p=StretchParams{anchor_rate:0.0,..Default::default()};
        for i in 0..1024{
            let x=v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::Seconds(0.01),p);
            assert!((x-0.25).abs()<1e-6);
        }
        assert_eq!(v.anchor_position(),0.0);
        let y=v.step(&pcm,48000.0,48000.0,None,false,false,GateRelease::Seconds(0.01),p);
        assert!(y>0.24&&y<0.25);
        for _ in 0..500{v.step(&pcm,48000.0,48000.0,None,false,false,GateRelease::Seconds(0.01),p);}
        assert!(v.is_finished());
    }
    #[test]fn unity_cyclic_is_transparent_and_grain_position_is_discrete(){
        let mut pcm=[0i16;2048];
        for (i,v) in pcm.iter_mut().enumerate(){*v=(i as i16).wrapping_mul(11);}
        let p=StretchParams{anchor_rate:1.0,pitch_ratio:1.0,cycle_ms:10.0,..Default::default()};
        let mut v=GrainPlayer::new();
        for i in 0..4096{
            let x=v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);
            assert!((x-f32::from(pcm[i%pcm.len()])/32768.0).abs()<1e-4,"frame {i}");
        }
        let p=StretchParams{anchor_rate:0.30,cycle_ms:10.0,..p};
        for i in 0..1921{
            v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);
        }
        assert!((v.chunk-480.0).abs()<0.01);
        assert!((v.anchor_position()-576.3).abs()<0.01);
    }
    #[test]fn frozen_cyclic_grains_repeat_at_the_selected_period(){
        let mut pcm=[0i16;2048];
        let mut rng=0x12345678u32;
        for v in &mut pcm{
            rng^=rng<<13;rng^=rng>>17;rng^=rng<<5;*v=(rng>>17) as i16;
        }
        let mut v=GrainPlayer::new();
        let p=StretchParams{anchor_rate:0.0,cycle_ms:10.0,..Default::default()};
        let mut out=[0.0f32;1920];
        for (i,x) in out.iter_mut().enumerate(){
            *x=v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);
        }
        // Once the outgoing grain exists, the frozen waveform is periodic
        // at 100 Hz (480 frames), including its overlap region.
        for i in 960..1440{
            assert!((out[i]-out[i+480]).abs()<1e-4,"cycle mismatch at {i}");
        }
        assert!(out[960..1440].iter().any(|x|x.abs()>0.1));
    }
    #[test]fn release_keeps_the_same_loop_read_heads(){
        let pcm=[-8192i16,0,8192,16384];
        let mut a=GrainPlayer::new();
        let p=StretchParams{anchor_rate:0.0,..Default::default()};
        for i in 0..1000{
            a.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::Seconds(0.01),p);
        }
        let mut b=a.clone();
        for i in 0..200{
            let released=a.step(&pcm,48000.0,48000.0,None,false,false,GateRelease::Seconds(0.01),p);
            let held=b.step(&pcm,48000.0,48000.0,None,true,true,GateRelease::Seconds(0.01),p);
            let env=1.0-(i+1) as f32/480.0;
            assert!((released-held*env).abs()<1e-5,"loop changed on release at {i}");
        }
    }
    #[test]fn modulation_conserves_source_distance(){
        let pcm=std::vec![8192i16;100_000];
        let mut v=GrainPlayer::new();
        let mut p=StretchParams{anchor_rate:0.3,..Default::default()};
        for i in 0..15000{
            p.pitch_ratio=if i<6000{0.5}else{1.7};
            p.anchor_rate=if i<9000{0.3}else{0.85};
            p.cycle_ms=if i<12000{10.0}else{17.3};
            v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,false,GateRelease::OneShot,p);
            assert!((v.chunk+v.pending_source-v.anchor).abs()<0.001,"source distance drift at {i}");
        }
    }
    #[test]fn quadrature_is_finite_and_empty_or_invalid_trigger_is_silent(){
        let mut v=GrainPlayer::new();let pcm=[1000i16;2048];
        let p=StretchParams{algorithm:GrainAlgorithm::Quadrature,pitch_ratio:f32::NAN,cycle_ms:f32::INFINITY,..Default::default()};
        assert_eq!(v.step(&pcm,48000.0,48000.0,Some(f32::NAN),true,true,GateRelease::OneShot,p),0.0);
        for i in 0..4000{
            assert!(v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p).is_finite());
        }
        assert_eq!(v.step(&[],48000.0,48000.0,None,true,true,GateRelease::OneShot,p),0.0);
    }
    #[test]fn new_player_is_finished_and_silent_without_trigger(){
        let pcm=[8192i16;1024];
        let mut v=GrainPlayer::new();
        assert!(v.is_finished());
        assert_eq!(v.anchor_position(),0.0);
        let p=StretchParams::default();
        assert_eq!(v.step(&pcm,48000.0,48000.0,None,true,true,GateRelease::OneShot,p),0.0);
        assert!(v.is_finished());
    }
    #[test]fn reset_clears_state_and_returns_to_silence(){
        let pcm=[8192i16;2048];
        let mut v=GrainPlayer::new();
        let p=StretchParams::default();
        for i in 0..200{v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);}
        assert!(!v.is_finished());
        v.reset();
        assert!(v.is_finished());
        assert_eq!(v.anchor_position(),0.0);
        assert_eq!(v.step(&pcm,48000.0,48000.0,None,true,true,GateRelease::OneShot,p),0.0);
    }
    #[test]fn invalid_trigger_velocity_is_silent_and_resets(){
        let pcm=[8192i16;2048];
        let mut v=GrainPlayer::new();
        let p=StretchParams::default();
        for vel in [0.0f32,-1.0,f32::NAN,f32::INFINITY,f32::NEG_INFINITY]{
            assert_eq!(v.step(&pcm,48000.0,48000.0,Some(vel),true,true,GateRelease::OneShot,p),0.0,"vel {vel}");
            assert!(v.is_finished());
            assert_eq!(v.anchor_position(),0.0);
        }
    }
    #[test]fn retrigger_resets_anchor_and_starts_fresh(){
        let pcm=[8192i16;2048];
        let mut v=GrainPlayer::new();
        let p=StretchParams{anchor_rate:0.5,..Default::default()};
        for i in 0..100{v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);}
        assert!(v.anchor_position()>10.0);
        v.step(&pcm,48000.0,48000.0,Some(1.0),true,true,GateRelease::OneShot,p);
        assert!(v.anchor_position()<2.0,"anchor {:.3} after retrigger",v.anchor_position());
    }
    #[test]fn source_length_or_rate_change_requires_retrigger(){
        let pcm=[8192i16;4800];
        let mut v=GrainPlayer::new();
        let p=StretchParams::default();
        for i in 0..50{v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);}
        assert!(!v.is_finished());
        // Different sample length: must not silently reinterpret heads.
        let short=[8192i16;2400];
        assert_eq!(v.step(&short,48000.0,48000.0,None,true,true,GateRelease::OneShot,p),0.0);
        assert!(v.is_finished());
        // Different source rate: same behavior.
        let mut v=GrainPlayer::new();
        for i in 0..50{v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);}
        assert_eq!(v.step(&pcm,44100.0,48000.0,None,true,true,GateRelease::OneShot,p),0.0);
        assert!(v.is_finished());
    }
    #[test]fn nonfinite_and_out_of_range_params_are_clamped_and_finite(){
        let pcm=[8192i16;4096];
        let mut v=GrainPlayer::new();
        let p=StretchParams{
            algorithm:GrainAlgorithm::Quadrature,
            anchor_rate:f32::INFINITY,
            pitch_ratio:f32::NAN,
            cycle_ms:-1000.0,
            overlap:f32::NAN,
        };
        for i in 0..300{
            let x=v.step(&pcm,f32::NAN,-f32::INFINITY,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);
            assert!(x.is_finite(),"frame {i}: {x}");
        }
        let p=StretchParams{
            algorithm:GrainAlgorithm::Cyclic,
            anchor_rate:5.0,
            pitch_ratio:100.0,
            cycle_ms:1000.0,
            overlap:2.0,
        };
        let mut v=GrainPlayer::new();
        for i in 0..300{
            let x=v.step(&pcm,1.0,1.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);
            assert!(x.is_finite(),"frame {i}: {x}");
        }
        let p=StretchParams{
            algorithm:GrainAlgorithm::Cyclic,
            anchor_rate:-1.0,
            pitch_ratio:0.0,
            cycle_ms:0.0,
            overlap:0.0,
        };
        let mut v=GrainPlayer::new();
        for i in 0..300{
            let x=v.step(&pcm,1e9,1e9,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);
            assert!(x.is_finite(),"frame {i}: {x}");
        }
    }
    #[test]fn velocity_is_clamped_to_one_and_a_half(){
        let pcm=[16384i16;2048];
        let p=StretchParams{anchor_rate:0.0,..Default::default()};
        let mut v=GrainPlayer::new();
        let x=v.step(&pcm,48000.0,48000.0,Some(2.0),true,true,GateRelease::OneShot,p);
        assert!(x.is_finite() && x.abs()<=1.5*0.5+1e-4,"x {x}");
        let mut v=GrainPlayer::new();
        let x=v.step(&pcm,48000.0,48000.0,Some(0.5),true,true,GateRelease::OneShot,p);
        assert!(x.is_finite() && x.abs()<=0.5*0.5+1e-4,"x {x}");
    }
    #[test]fn outputs_stay_bounded_in_looping_mode(){
        let mut pcm=[0i16;4096];
        let mut rng=0x12345678u32;
        for s in &mut pcm{
            rng^=rng<<13;rng^=rng>>17;rng^=rng<<5;
            *s=(rng>>17) as i16;
        }
        let p=StretchParams{anchor_rate:0.7,pitch_ratio:1.8,cycle_ms:7.0,overlap:0.4,algorithm:GrainAlgorithm::Quadrature};
        let mut v=GrainPlayer::new();
        for i in 0..4000{
            let x=v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);
            assert!(x.is_finite(),"frame {i}: {x}");
            assert!(x.abs()<=1.5+1e-3,"frame {i}: {x}");
        }
    }
    #[test]fn anchor_advances_by_base_times_speed(){
        let pcm=[8192i16;2048];
        let mut v=GrainPlayer::new();
        let p=StretchParams{anchor_rate:0.5,pitch_ratio:1.0,..Default::default()};
        for i in 0..1000{
            v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);
        }
        assert!((v.anchor_position()-500.0).abs()<0.1,"anchor {}",v.anchor_position());
    }
    #[test]fn non_looping_grain_fades_and_finishes_at_end_of_source(){
        let pcm=[8192i16;480];
        let mut v=GrainPlayer::new();
        let p=StretchParams{anchor_rate:1.0,pitch_ratio:1.0,..Default::default()};
        let mut saw_nonzero=false;
        let mut finished_at=None;
        for i in 0..5000{
            let x=v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,false,GateRelease::OneShot,p);
            assert!(x.is_finite(),"frame {i}: {x}");
            if x.abs()>1e-3{saw_nonzero=true;}
            if v.is_finished(){finished_at=Some(i);break;}
        }
        assert!(saw_nonzero,"never produced output");
        assert!(finished_at.is_some(),"never finished");
        assert!(v.anchor_position()>=480.0-1.0,"anchor {}",v.anchor_position());
    }
    #[test]fn non_looping_start_fade_keeps_first_frames_quiet(){
        let pcm=[16384i16;2048];
        let mut v=GrainPlayer::new();
        let p=StretchParams{anchor_rate:0.0,pitch_ratio:1.0,..Default::default()};
        let x=v.step(&pcm,48000.0,48000.0,Some(1.0),true,false,GateRelease::OneShot,p);
        // fade = max(0.002*48000,1) = 96 frames; start = 1/96.
        assert!(x.abs()<0.02,"first frame {x}");
    }
    #[test]fn one_shot_gate_off_does_not_stop_grain(){
        let pcm=[8192i16;2048];
        let mut v=GrainPlayer::new();
        let p=StretchParams{anchor_rate:0.0,..Default::default()};
        for i in 0..100{v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);}
        let mut saw_nonzero=false;
        for _ in 0..100{
            let x=v.step(&pcm,48000.0,48000.0,None,false,true,GateRelease::OneShot,p);
            if x.abs()>1e-3{saw_nonzero=true;}
        }
        assert!(saw_nonzero,"one-shot gate-off stopped the grain");
        assert!(!v.is_finished());
    }
    #[test]fn release_with_zero_seconds_stops_immediately(){
        let pcm=[8192i16;2048];
        let mut v=GrainPlayer::new();
        let p=StretchParams::default();
        for i in 0..50{v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::Seconds(0.0),p);}
        assert!(!v.is_finished());
        let x=v.step(&pcm,48000.0,48000.0,None,false,true,GateRelease::Seconds(0.0),p);
        assert_eq!(x,0.0);
        assert!(v.is_finished());
    }
    #[test]fn release_seconds_decays_and_cannot_be_resurrected_by_gate_on(){
        let pcm=[8192i16;4800];
        let mut v=GrainPlayer::new();
        let p=StretchParams{anchor_rate:0.0,..Default::default()};
        for i in 0..200{v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::Seconds(0.02),p);}
        v.step(&pcm,48000.0,48000.0,None,false,true,GateRelease::Seconds(0.02),p);
        assert!(v.releasing);
        let mut prev_env=v.env;
        for _ in 0..1300{
            v.step(&pcm,48000.0,48000.0,None,true,true,GateRelease::Seconds(0.02),p);
            assert!(v.env<=prev_env+1e-9,"env increased during release: {:.6} -> {:.6}",prev_env,v.env);
            prev_env=v.env;
            if v.is_finished(){break;}
        }
        assert!(v.is_finished(),"release never finished");
    }
    #[test]fn quadrature_frozen_and_looping_stays_finite_and_bounded(){
        let mut pcm=[0i16;1024];
        let mut rng=0xabcdefu32;
        for s in &mut pcm{
            rng^=rng<<13;rng^=rng>>17;rng^=rng<<5;
            *s=(rng>>17) as i16;
        }
        let p=StretchParams{algorithm:GrainAlgorithm::Quadrature,anchor_rate:0.0,pitch_ratio:1.0,cycle_ms:8.0,..Default::default()};
        let mut v=GrainPlayer::new();
        for i in 0..2000{
            let x=v.step(&pcm,48000.0,48000.0,(i==0).then_some(1.0),true,true,GateRelease::OneShot,p);
            assert!(x.is_finite() && x.abs()<=1.0+1e-3,"frame {i}: {x}");
        }
    }
    #[test]fn same_inputs_produce_identical_output_bit_for_bit(){
        let mut pcm=[0i16;4096];
        let mut rng=0x9e3779b9u32;
        for s in &mut pcm{
            rng^=rng<<13;rng^=rng>>17;rng^=rng<<5;
            *s=(rng>>17) as i16;
        }
        let p=StretchParams{anchor_rate:0.37,pitch_ratio:1.4,cycle_ms:13.0,overlap:0.3,algorithm:GrainAlgorithm::Quadrature};
        let mut a=GrainPlayer::new();
        let mut b=GrainPlayer::new();
        for i in 0..3000{
            let trig=(i==0).then_some(1.2);
            let x=a.step(&pcm,44100.0,48000.0,trig,true,i<2000,GateRelease::Seconds(0.03),p);
            let y=b.step(&pcm,44100.0,48000.0,trig,true,i<2000,GateRelease::Seconds(0.03),p);
            assert_eq!(x.to_bits(),y.to_bits(),"frame {i}");
        }
    }
    #[test]fn output_is_bounded_for_extreme_host_rate_ratio(){
        let pcm=[8192i16;1024];
        let mut v=GrainPlayer::new();
        let p=StretchParams{anchor_rate:2.0,pitch_ratio:8.0,cycle_ms:60.0,overlap:0.5,..Default::default()};
        for i in 0..500{
            let x=v.step(&pcm,384000.0,8000.0,(i==0).then_some(1.0),true,false,GateRelease::OneShot,p);
            assert!(x.is_finite() && x.abs()<=1.5+1e-3,"frame {i}: {x}");
        }
    }
}
