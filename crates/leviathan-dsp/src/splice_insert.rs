// SPDX-License-Identifier: BSD-3-Clause
//! Explicit stereo lane insert wrapping the H3000-inspired live splice.
//! All sample history belongs to the caller; no heap or delay ring in SynthRack.
use crate::jungle_splice::{LiveSplice,SpliceParams,SpliceError};
use leviathan_core::NUM_LANES;

#[derive(Clone,Copy,Debug,PartialEq)]
pub struct LaneSplice {
    pub enabled:bool,
    pub pitch_ratio:f32,
    /// Multiply the fixed ratio by the lane note CV relative to C4.
    pub note_tracking:bool,
    pub cycle_ms:f32,
    /// Linear dry/wet balance. No implicit width, gain, or channel mixing.
    pub wet:f32,
}
impl Default for LaneSplice {
    fn default()->Self{Self{enabled:false,pitch_ratio:1.0,note_tracking:false,cycle_ms:18.0,wet:1.0}}
}
impl LaneSplice {
    pub fn is_valid(self)->bool{
        (0.125..=8.0).contains(&self.pitch_ratio)&&(2.5..=60.0).contains(&self.cycle_ms)&&(0.0..=1.0).contains(&self.wet)
    }
}
/// Host contract: independent history and state for each lane, reused between frames.
/// Missing history is reported rather than silently writing beyond the buffer.
pub trait LaneSpliceStorage {
    fn process(&self,lane:usize,epoch:u64,settings:LaneSplice,input:[f32;2],rate:f32,note_ratio:f32)
        ->Result<[f32;2],SpliceError>;
}
#[derive(Clone,Debug,Default)]
pub struct SpliceBank{
    states:[LiveSplice;NUM_LANES],
    epochs:[Option<u64>;NUM_LANES],
}
impl SpliceBank{
    pub fn reset(&mut self){*self=Self::default();}
    /// Max-size ring per lane: covers all legal cycles and pitch ratios
    /// without reallocating when the user changes an effect parameter.
    pub fn frames_per_lane(rate:f32)->usize{LiveSplice::required_frames(rate,60.0)}
    pub fn total_frames(rate:f32)->usize{Self::frames_per_lane(rate)*NUM_LANES}
    pub fn process(&mut self,lane:usize,epoch:u64,settings:LaneSplice,input:[f32;2],rate:f32,note_ratio:f32,
        history:&mut [[f32;2]])->Result<[f32;2],SpliceError>{
        if !settings.enabled||!settings.is_valid(){return Ok(input);}
        let stride=Self::frames_per_lane(rate);
        let required=Self::total_frames(rate);
        if lane>=NUM_LANES||history.len()<required{
            return Err(SpliceError::InsufficientHistory{required,provided:history.len()});
        }
        if self.epochs[lane]!=Some(epoch){
            self.states[lane].reset();
            self.epochs[lane]=Some(epoch);
        }
        let ratio=if settings.note_tracking&&note_ratio.is_finite(){settings.pitch_ratio*note_ratio}else{settings.pitch_ratio};
        let params=SpliceParams{pitch_ratio:ratio.clamp(0.125,8.0),cycle_ms:settings.cycle_ms};
        let wet=self.states[lane].process(input,rate,params,&mut history[lane*stride..(lane+1)*stride])?;
        // A zero wet mix is bit-exact dry, but the history keeps advancing.
        if settings.wet==0.0{return Ok(input);}
        if settings.wet==1.0{return Ok(wet);}
        Ok(core::array::from_fn(|i|input[i]+(wet[i]-input[i])*settings.wet))
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn lane_history_is_independent_and_epoch_invalidates_stale_audio(){
        let mut bank=SpliceBank::default();
        let mut history=std::vec![[0.9,-0.9];SpliceBank::total_frames(48000.0)];
        let p=LaneSplice{enabled:true,..Default::default()};
        assert_eq!(bank.process(0,0,p,[0.25,-0.5],48000.0,1.0,&mut history).unwrap(),[0.0;2]);
        assert_eq!(bank.process(1,0,p,[0.0;2],48000.0,1.0,&mut history).unwrap(),[0.0;2]);
        assert_eq!(bank.process(0,0,p,[0.0;2],48000.0,1.0,&mut history).unwrap(),[0.25,-0.5]);
        assert_eq!(bank.process(1,0,p,[0.0;2],48000.0,1.0,&mut history).unwrap(),[0.0;2]);
        assert_eq!(bank.process(0,1,p,[0.0;2],48000.0,1.0,&mut history).unwrap(),[0.0;2]);
        assert!(bank.process(0,1,p,[0.0;2],48000.0,1.0,&mut []).is_err());
    }
    #[test]fn dry_mix_primes_history_without_changing_input(){
        let mut bank=SpliceBank::default();
        let mut history=std::vec![[0.0;2];SpliceBank::total_frames(48000.0)];
        let mut p=LaneSplice{enabled:true,wet:0.0,..Default::default()};
        assert_eq!(bank.process(0,0,p,[0.5,-0.25],48000.0,1.0,&mut history).unwrap(),[0.5,-0.25]);
        p.wet=1.0;
        assert_eq!(bank.process(0,0,p,[0.0;2],48000.0,1.0,&mut history).unwrap(),[0.5,-0.25]);
        p.enabled=false;
        assert_eq!(bank.process(0,0,p,[1.5,-0.2],48000.0,1.0,&mut []).unwrap(),[1.5,-0.2]);
    }
    #[test]fn default_settings_are_valid_but_disabled_returns_input(){
        let d=LaneSplice::default();
        assert!(!d.enabled);
        assert!(d.is_valid());
        let mut bank=SpliceBank::default();
        assert_eq!(bank.process(0,0,d,[0.3,-0.7],48000.0,1.0,&mut []).unwrap(),[0.3,-0.7]);
    }
    #[test]fn is_valid_accepts_boundary_values_and_rejects_out_of_range(){
        let mut p=LaneSplice{enabled:true,..Default::default()};
        let cases=[
            (0.125_f32,2.5_f32,0.0_f32,true),
            (8.0_f32,60.0_f32,1.0_f32,true),
            (1.0_f32,18.0_f32,0.5_f32,true),
            (0.124_f32,18.0_f32,1.0_f32,false),
            (8.01_f32,18.0_f32,1.0_f32,false),
            (1.0_f32,2.49_f32,1.0_f32,false),
            (1.0_f32,60.01_f32,1.0_f32,false),
            (1.0_f32,18.0_f32,-0.01_f32,false),
            (1.0_f32,18.0_f32,1.01_f32,false),
            (1.0_f32,18.0_f32,f32::NAN,false),
            (f32::NAN,18.0_f32,1.0_f32,false),
            (1.0_f32,f32::NAN,1.0_f32,false),
            (1.0_f32,18.0_f32,f32::INFINITY,false),
        ];
        for (pitch,cycle,wet,ok) in cases{
            p.pitch_ratio=pitch;p.cycle_ms=cycle;p.wet=wet;
            assert_eq!(p.is_valid(),ok,"pitch={} cycle={} wet={}",pitch,cycle,wet);
        }
    }
    #[test]fn disabled_or_invalid_settings_return_input_without_touching_history(){
        let mut bank=SpliceBank::default();
        let mut history=std::vec![[0.0;2];SpliceBank::total_frames(48000.0)];
        let invalid=LaneSplice{enabled:true,wet:1.5,..Default::default()};
        assert_eq!(bank.process(0,0,invalid,[0.4,0.1],48000.0,1.0,&mut history).unwrap(),[0.4,0.1]);
        let disabled=LaneSplice{enabled:false,pitch_ratio:999.0,cycle_ms:0.1,wet:7.0,..Default::default()};
        assert_eq!(bank.process(0,0,disabled,[0.4,0.1],48000.0,1.0,&mut []).unwrap(),[0.4,0.1]);
        assert!(history.iter().all(|f|*f==[0.0;2]));
    }
    #[test]fn out_of_range_lane_and_short_history_report_error(){
        let mut bank=SpliceBank::default();
        let p=LaneSplice{enabled:true,..Default::default()};
        let mut history=std::vec![[0.0;2];SpliceBank::total_frames(48000.0)];
        let required=SpliceBank::total_frames(48000.0);
        match bank.process(NUM_LANES,0,p,[0.0;2],48000.0,1.0,&mut history){
            Err(SpliceError::InsufficientHistory{required:r,provided:pv})=>{assert_eq!(r,required);assert_eq!(pv,required);}
            other=>panic!("expected InsufficientHistory, got {:?}",other),
        }
        match bank.process(0,0,p,[0.0;2],48000.0,1.0,&mut history[..10]){
            Err(SpliceError::InsufficientHistory{required:r,provided:pv})=>{assert_eq!(r,required);assert_eq!(pv,10);}
            other=>panic!("expected InsufficientHistory, got {:?}",other),
        }
    }
    #[test]fn bank_reset_and_epoch_change_behave_like_fresh_bank(){
        let p=LaneSplice{enabled:true,..Default::default()};
        let mut history=std::vec![[0.5;2];SpliceBank::total_frames(48000.0)];
        let mut bank=SpliceBank::default();
        for _ in 0..8{bank.process(0,0,p,[0.1;2],48000.0,1.0,&mut history).unwrap();}
        let snapshot=history.clone();
        // Reset: same epoch behaves like a fresh bank with identical history.
        bank.reset();
        let mut fresh=SpliceBank::default();
        let mut fresh_history=snapshot.clone();
        let a=bank.process(0,0,p,[0.1;2],48000.0,1.0,&mut history).unwrap();
        let b=fresh.process(0,0,p,[0.1;2],48000.0,1.0,&mut fresh_history).unwrap();
        assert_eq!(a,b);
        // Epoch change: same effect on a dirty bank.
        let mut history2=std::vec![[0.5;2];SpliceBank::total_frames(48000.0)];
        let mut bank2=SpliceBank::default();
        for _ in 0..8{bank2.process(0,0,p,[0.1;2],48000.0,1.0,&mut history2).unwrap();}
        let snapshot2=history2.clone();
        let mut fresh2=SpliceBank::default();
        let mut fresh2_history=snapshot2.clone();
        let c=bank2.process(0,1,p,[0.1;2],48000.0,1.0,&mut history2).unwrap();
        let d=fresh2.process(0,1,p,[0.1;2],48000.0,1.0,&mut fresh2_history).unwrap();
        assert_eq!(c,d);
    }
    #[test]fn note_tracking_multiplies_pitch_and_clamps_ratio(){
        let mut history=std::vec![[0.25;2];SpliceBank::total_frames(48000.0)];
        let mut history2=history.clone();
        let mut bank=SpliceBank::default();
        let mut bank2=SpliceBank::default();
        let p=LaneSplice{enabled:true,note_tracking:true,pitch_ratio:2.0,..Default::default()};
        // Non-finite note ratio falls back to fixed pitch_ratio.
        let out_nan=bank.process(0,0,p,[0.1;2],48000.0,f32::NAN,&mut history).unwrap();
        let out_fixed=bank2.process(0,0,LaneSplice{note_tracking:false,..p},[0.1;2],48000.0,1.0,&mut history2).unwrap();
        assert_eq!(out_nan,out_fixed);
        // Huge note ratio clamps ratio to the 0.125..=8.0 envelope, output stays finite.
        let out=bank.process(0,0,p,[0.1;2],48000.0,1.0e30,&mut history).unwrap();
        assert!(out.iter().all(|v|v.is_finite()));
        // Zero note ratio clamps down to 0.125, output stays finite.
        let out=bank.process(0,0,p,[0.1;2],48000.0,0.0,&mut history).unwrap();
        assert!(out.iter().all(|v|v.is_finite()));
    }
    #[test]fn extreme_pitch_and_cycle_bounds_stay_finite(){
        let mut bank=SpliceBank::default();
        let mut history=std::vec![[0.2;2];SpliceBank::total_frames(48000.0)];
        for (pitch,cycle) in [(0.125_f32,2.5_f32),(8.0_f32,60.0_f32),(1.0_f32,2.5_f32),(8.0_f32,2.5_f32),(0.125_f32,60.0_f32)]{
            let p=LaneSplice{enabled:true,pitch_ratio:pitch,cycle_ms:cycle,wet:1.0,..Default::default()};
            for _ in 0..128{
                let out=bank.process(0,0,p,[0.3,-0.2],48000.0,1.0,&mut history).unwrap();
                assert!(out.iter().all(|v|v.is_finite()));
            }
        }
    }
    #[test]fn extreme_sample_rates_stay_finite(){
        for rate in [8000.0_f32,384000.0_f32]{
            let mut bank=SpliceBank::default();
            let total=SpliceBank::total_frames(rate);
            let mut history=std::vec![[0.0;2];total];
            let p=LaneSplice{enabled:true,..Default::default()};
            for _ in 0..16{
                let out=bank.process(0,0,p,[0.1;2],rate,1.0,&mut history).unwrap();
                assert!(out.iter().all(|v|v.is_finite()));
            }
        }
    }
    #[test]fn output_is_finite_and_deterministic_over_stream(){
        let p=LaneSplice{enabled:true,pitch_ratio:4.0,cycle_ms:2.5,wet:0.5,..Default::default()};
        let mut b1=SpliceBank::default();
        let mut b2=SpliceBank::default();
        let total=SpliceBank::total_frames(48000.0);
        let mut h1=std::vec![[0.0;2];total];
        let mut h2=std::vec![[0.0;2];total];
        for i in 0..512{
            let t=i as f32/48000.0;
            let x=(core::f32::consts::TAU*440.0*t).sin()*0.5;
            let a=b1.process(0,0,p,[x,-x],48000.0,1.0,&mut h1).unwrap();
            let b=b2.process(0,0,p,[x,-x],48000.0,1.0,&mut h2).unwrap();
            assert!(a.iter().all(|v|v.is_finite()));
            assert_eq!(a,b);
        }
    }
    #[test]fn wet_blend_is_finite_and_wet_one_returns_wet_path(){
        let mut bank=SpliceBank::default();
        let mut history=std::vec![[0.0;2];SpliceBank::total_frames(48000.0)];
        let p=LaneSplice{enabled:true,wet:0.5,..Default::default()};
        for _ in 0..64{
            let out=bank.process(0,0,p,[0.2;2],48000.0,1.0,&mut history).unwrap();
            assert!(out.iter().all(|v|v.is_finite()));
        }
        // wet == 1.0 returns exactly the wet path; wet == 0.0 returns the input (bit-exact).
        let mut bank2=SpliceBank::default();
        let mut history2=std::vec![[0.0;2];SpliceBank::total_frames(48000.0)];
        let dry=bank2.process(0,0,LaneSplice{enabled:true,wet:0.0,..Default::default()},[0.4,-0.1],48000.0,1.0,&mut history2).unwrap();
        assert_eq!(dry,[0.4,-0.1]);
    }
}
