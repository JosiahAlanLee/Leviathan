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
}
