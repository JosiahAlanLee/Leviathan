//! Independent OPN2 native converter and optional host-rate PCM effect.
//! The hardware-style nonlinear transfer is per multiplexed channel slot,
//! before summation; the host effect is intentionally a different operation.
use crate::genesis_filter::{sample_rate, finite_input, flush, svf_g};

/// As supplied by the OPN2 adaptation of ymfm: negative codes shift -3,
/// nonnegative codes +4. The transition from -1 to 0 spans eight codes.
pub const fn ladder_code(code: i32) -> i32 {
    if code < 0 { code.saturating_sub(3) } else { code.saturating_add(4) }
}
pub const fn ladder_code_ac(code: i32) -> i32 {
    if code < 0 { code.saturating_sub(7) } else { code }
}

/// Resolution must be chosen at carrier accumulation, not after summation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NativeDac {
    NmosLadder,
    #[default]
    Linear9,
    Linear14,
}
impl NativeDac {
    /// Right shift and symmetric positive clipping ceiling for the FM
    /// algorithm output accumulator, matching the supplied OPN2 implementation.
    pub const fn carrier_format(self) -> (u32,i32) {
        match self { Self::NmosLadder | Self::Linear9 => (5,256), Self::Linear14 => (0,8191) }
    }
    /// Convert one chip frame of six stereo channel slots in register order.
    /// A silent or unpanned channel is zero before conversion. Channel six
    /// may contain the signed DAC latch rather than its FM carrier.
    pub fn convert(self, slots: [[i32;2];6]) -> [i32;2] {
        let mut sum = [0i32;2];
        for slot in slots {
            for ch in 0..2 {
                let v = match self {
                    Self::NmosLadder => ladder_code(slot[ch].clamp(-257,256)),
                    Self::Linear9 => slot[ch].clamp(-257,256),
                    Self::Linear14 => slot[ch].clamp(-8192,8191),
                };
                sum[ch] += v;
            }
        }
        match self {
            Self::NmosLadder => sum.map(|x| x * 128 * 64 / (6*65)),
            Self::Linear9 => sum.map(|x| x * 128 / 6),
            Self::Linear14 => sum.map(|x| (x >> 1).clamp(-32768,32767)),
        }
    }
    /// Optional constant idle-offset removal; no frequency shaping or gain.
    pub fn remove_idle_bias(self, frame:[i32;2])->[i32;2] {
        match self { Self::NmosLadder => frame.map(|x|x.saturating_sub(504)), _=>frame }
    }
}

/// A standalone creative converter for arbitrary stereo host audio. This
/// is not register-level channel-six timing or a motherboard simulation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PcmMode {
    #[default]
    Bypass,
    Linear9,
    Ladder9,
    /// Shared stereo clock, independent channel words. Jitter is a
    /// deterministic sample-hold approximation, not Z80/VDP emulation.
    Pcm8 { rate_hz:f32, jitter:f32, ladder:bool, prefilter:bool },
}

#[derive(Clone, Debug)]
pub struct PcmDac {
    mode:PcmMode, phase:f32, threshold:f32, held:[f32;2],
    pre:[f32;2], seed:u32, rate:f32,
}
impl Default for PcmDac { fn default()->Self { Self::new(PcmMode::Bypass) } }
impl PcmDac {
    pub const fn new(mode:PcmMode)->Self {
        Self {mode,phase:1.0,threshold:1.0,held:[0.0;2],pre:[0.0;2],seed:1,rate:0.0}
    }
    pub fn mode(&self)->PcmMode { self.mode }
    pub fn reset(&mut self) { *self=Self::new(self.mode); }
    pub fn set_mode(&mut self,mode:PcmMode) {
        if self.mode != mode { *self=Self::new(mode); }
    }
    pub fn process(&mut self,frame:[f32;2],host_rate:f32)->[f32;2] {
        let rate=sample_rate(host_rate);
        if self.rate!=rate {self.reset();self.rate=rate;}
        if self.mode==PcmMode::Bypass {return frame;}
        let x=frame.map(|x|finite_input(x).clamp(-1.0,1.0));
        match self.mode {
            PcmMode::Bypass=>frame,
            PcmMode::Linear9=>x.map(|v|q9(v,false)),
            PcmMode::Ladder9=>x.map(|v|q9(v,true)),
            PcmMode::Pcm8{rate_hz,jitter,ladder,prefilter}=>{
                let hz=if rate_hz.is_finite(){rate_hz.clamp(2000.0,rate)}else{13300.0_f32.min(rate)};
                let jitter=if jitter.is_finite(){jitter.clamp(0.0,1.0)}else{0.0};
                if prefilter {
                    let g=svf_g(0.46*hz,rate);
                    for ch in 0..2 {self.pre[ch]=flush(self.pre[ch]+g/(1.0+g)*(x[ch]-self.pre[ch]));}
                }else{self.pre=x;}
                self.phase+=hz/rate;
                // At most one observed host frame per latch; discard
                // extra sub-host events while maintaining fractional time.
                let mut latch=false;
                while self.phase>=self.threshold {
                    self.phase-=self.threshold;
                    self.seed=lowbias(self.seed.wrapping_add(1));
                    let r=(self.seed&0xffff) as f32/32768.0-1.0;
                    self.threshold=(1.0+0.36*jitter*r).clamp(0.64,1.36);
                    latch=true;
                }
                if latch {
                    self.held=self.pre.map(|v|{
                        let code=(v*128.0+if v>=0.0{0.5}else{-0.5}) as i32;
                        let signed=code.clamp(-128,127)*2;
                        if ladder {ladder_code_ac(signed) as f32/263.0} else {signed as f32/256.0}
                    });
                }
                self.held
            }
        }
    }
}
fn q9(x:f32,ladder:bool)->f32 {
    let code=((x*256.0) as i32).clamp(-256,255);
    if ladder {ladder_code_ac(code) as f32/263.0} else {code as f32/256.0}
}
fn lowbias(mut x:u32)->u32 {
    x^=x>>16;x=x.wrapping_mul(0x7feb352d);x^=x>>15;
    x=x.wrapping_mul(0x846ca68b);x^(x>>16)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn native_transfer_is_per_slot_and_bias_is_explicit(){
        let d=NativeDac::NmosLadder;
        assert_eq!(d.convert([[0;2];6]),[504;2]);
        assert_eq!(d.remove_idle_bias(d.convert([[0;2];6])),[0;2]);
        let mut slots=[[0;2];6];slots[0]=[-1,0];slots[1]=[1,0];
        assert_ne!(d.convert(slots)[0],d.convert(slots)[1]);
        assert_eq!(NativeDac::Linear9.convert(slots),[0;2]);
        assert_eq!(NativeDac::Linear14.convert([[0;2];6]),[0;2]);
        assert_eq!(ladder_code(0)-ladder_code(-1),8);
    }
    #[test] fn pcm_bypass_and_stereo_symmetry(){
        let mut d=PcmDac::default();
        assert_eq!(d.process([1.5,-0.7],48000.0),[1.5,-0.7]);
        d.set_mode(PcmMode::Pcm8{rate_hz:13300.0,jitter:0.3,ladder:true,prefilter:true});
        let mut copy=d.clone();
        for i in 0..4000 {
            let x=if i%64<32{0.25}else{-0.25};
            let a=d.process([x,x],48000.0);
            assert_eq!(a[0],a[1]);assert_eq!(a,copy.process([x,x],48000.0));
        }
        d.reset();assert_eq!(d.process([0.0;2],48000.0),[0.0;2]);
    }
    #[test] fn native_default_is_linear9_and_carrier_format_matches_mode(){
        assert_eq!(NativeDac::default(),NativeDac::Linear9);
        assert_eq!(NativeDac::NmosLadder.carrier_format(),(5,256));
        assert_eq!(NativeDac::Linear9.carrier_format(),(5,256));
        assert_eq!(NativeDac::Linear14.carrier_format(),(0,8191));
    }
    #[test] fn ladder_code_boundaries(){
        assert_eq!(ladder_code(-1000),-1003);
        assert_eq!(ladder_code(-1),-4);
        assert_eq!(ladder_code(0),4);
        assert_eq!(ladder_code(1000),1004);
        assert_eq!(ladder_code_ac(-1000),-1007);
        assert_eq!(ladder_code_ac(-1),-8);
        assert_eq!(ladder_code_ac(0),0);
        assert_eq!(ladder_code_ac(1000),1000);
    }
    #[test] fn native_linear9_sums_clamped_slots_and_scales_by_one_sixth(){
        let mut slots=[[0;2];6];
        slots[0]=[6,-6];slots[1]=[1000,-1000];
        let out=NativeDac::Linear9.convert(slots);
        // Clamp(-257,256): slot0 6 + slot1 256 = 262 per ch; ch1: -6 + -257 = -263.
        assert_eq!(out,[262*128/6,(-263)*128/6]);
    }
    #[test] fn native_linear14_clamps_and_shifts(){
        let mut slots=[[0;2];6];
        slots[0]=[8191,-8192];slots[1]=[10000,-10000];
        let out=NativeDac::Linear14.convert(slots);
        assert_eq!(out[0],(8191+8191)>>1);
        assert_eq!(out[1],(-8192-8192)>>1);
    }
    #[test] fn native_linear14_output_bounded_by_int16(){
        let slots=[[8191;2];6];
        let out=NativeDac::Linear14.convert(slots);
        assert_eq!(out,[24573;2]);
        let slots=[[-8192;2];6];
        let out=NativeDac::Linear14.convert(slots);
        assert_eq!(out,[-24576;2]);
    }
    #[test] fn native_nmos_ladder_per_channel_is_independent(){
        let mut slots=[[0;2];6];slots[2]=[5,-5];
        let a=NativeDac::NmosLadder.convert(slots);
        slots[2]=[-5,5];
        let b=NativeDac::NmosLadder.convert(slots);
        assert_eq!(a[0],b[1]);
        assert_eq!(a[1],b[0]);
    }
    #[test] fn native_remove_idle_bias_only_affects_nmos(){
        assert_eq!(NativeDac::NmosLadder.remove_idle_bias([1000,-1000]),[496,-1504]);
        assert_eq!(NativeDac::Linear9.remove_idle_bias([1000,-1000]),[1000,-1000]);
        assert_eq!(NativeDac::Linear14.remove_idle_bias([1000,-1000]),[1000,-1000]);
    }
    #[test] fn pcm_accessors_and_default(){
        let d=PcmDac::default();
        assert_eq!(d.mode(),PcmMode::Bypass);
        let m=PcmMode::Pcm8{rate_hz:12000.0,jitter:0.5,ladder:false,prefilter:false};
        let d=PcmDac::new(m);
        assert_eq!(d.mode(),m);
    }
    #[test] fn pcm_bypass_returns_frame_unchanged_even_nonfinite(){
        let mut d=PcmDac::default();
        let out=d.process([f32::NAN,f32::INFINITY],f32::NAN);
        assert!(out[0].is_nan());
        assert!(out[1].is_infinite());
        assert_eq!(d.process([0.25,-0.25],96000.0),[0.25,-0.25]);
    }
    #[test] fn pcm_linear9_scales_and_is_bounded(){
        let mut d=PcmDac::new(PcmMode::Linear9);
        let out=d.process([1.0,-1.0],48000.0);
        assert!((out[0]-255.0/256.0).abs()<1e-6);
        assert!((out[1]-(-1.0)).abs()<1e-6);
        let mut d=PcmDac::new(PcmMode::Ladder9);
        let out=d.process([1.0,-1.0],48000.0);
        assert!((out[0]-255.0/263.0).abs()<1e-6);
        assert!((out[1]-(-1.0)).abs()<1e-6);
    }
    #[test] fn pcm_linear9_nonfinite_input_yields_zero(){
        let mut d=PcmDac::new(PcmMode::Linear9);
        assert_eq!(d.process([f32::NAN,f32::INFINITY],48000.0),[0.0,0.0]);
        let mut d=PcmDac::new(PcmMode::Ladder9);
        assert_eq!(d.process([f32::NEG_INFINITY,f32::NAN],48000.0),[0.0,0.0]);
    }
    #[test] fn pcm_linear9_output_bounded_over_sweep(){
        for mode in [PcmMode::Linear9,PcmMode::Ladder9] {
            let mut d=PcmDac::new(mode);
            let mut i=-100;
            while i<=100 {
                let x=i as f32/100.0;
                let out=d.process([x,-x],48000.0);
                for v in out {
                    assert!(v.is_finite());
                    assert!(v.abs()<=1.0);
                }
                i+=1;
            }
        }
    }
    #[test] fn pcm_reset_restores_fresh_state_keeping_mode(){
        let mut d=PcmDac::new(PcmMode::Linear9);
        d.process([0.5,0.5],48000.0);
        d.reset();
        assert_eq!(d.mode(),PcmMode::Linear9);
        let mut fresh=PcmDac::new(PcmMode::Linear9);
        assert_eq!(d.process([0.5,0.5],48000.0),fresh.process([0.5,0.5],48000.0));
    }
    #[test] fn pcm_set_mode_same_keeps_state_different_resets(){
        let mut d=PcmDac::new(PcmMode::Pcm8{rate_hz:13300.0,jitter:0.3,ladder:true,prefilter:true});
        let mut clone=d.clone();
        for i in 0..200 {
            let x=(i%32) as f32/32.0-0.5;
            let a=d.process([x,-x],48000.0);
            let b=clone.process([x,-x],48000.0);
            assert_eq!(a,b);
        }
        d.set_mode(PcmMode::Pcm8{rate_hz:13300.0,jitter:0.3,ladder:true,prefilter:true});
        let after=d.process([0.1,-0.1],48000.0);
        let same=clone.process([0.1,-0.1],48000.0);
        assert_eq!(after,same);
        d.set_mode(PcmMode::Linear9);
        let mut fresh=PcmDac::new(PcmMode::Linear9);
        assert_eq!(d.process([0.1,-0.1],48000.0),fresh.process([0.1,-0.1],48000.0));
    }
    #[test] fn pcm_rate_change_resets_state(){
        let mut d=PcmDac::new(PcmMode::Pcm8{rate_hz:13300.0,jitter:0.3,ladder:false,prefilter:true});
        for _ in 0..50 {d.process([0.25,-0.25],48000.0);}
        let out_at_96=d.process([0.25,-0.25],96000.0);
        let mut fresh=PcmDac::new(PcmMode::Pcm8{rate_hz:13300.0,jitter:0.3,ladder:false,prefilter:true});
        assert_eq!(out_at_96,fresh.process([0.25,-0.25],96000.0));
    }
    #[test] fn pcm8_output_bounded_finite_and_deterministic(){
        for (prefilter,ladder) in [(false,false),(true,false),(false,true),(true,true)] {
            let mut d=PcmDac::new(PcmMode::Pcm8{rate_hz:13300.0,jitter:0.5,ladder,prefilter});
            let mut clone=d.clone();
            for i in 0..500 {
                let x=((i*7)%100) as f32/100.0-0.5;
                let a=d.process([x,-x],48000.0);
                let b=clone.process([x,-x],48000.0);
                assert_eq!(a,b);
                for v in a {
                    assert!(v.is_finite());
                    assert!(v.abs()<=1.0);
                }
            }
        }
    }
    #[test] fn pcm8_nonfinite_rate_hz_and_jitter_fall_back(){
        let mut d=PcmDac::new(PcmMode::Pcm8{rate_hz:f32::NAN,jitter:f32::INFINITY,ladder:false,prefilter:false});
        let out=d.process([0.5,-0.5],48000.0);
        for v in out {assert!(v.is_finite());assert!(v.abs()<=1.0);}
    }
    #[test] fn pcm8_zero_input_holds_zero(){
        for prefilter in [false,true] {
            let mut d=PcmDac::new(PcmMode::Pcm8{rate_hz:13300.0,jitter:0.0,ladder:false,prefilter});
            for _ in 0..20 {
                assert_eq!(d.process([0.0,0.0],48000.0),[0.0,0.0]);
            }
        }
    }
    #[test] fn pcm8_low_rate_clamped_to_floor(){
        let mut d=PcmDac::new(PcmMode::Pcm8{rate_hz:1.0,jitter:0.0,ladder:false,prefilter:false});
        for _ in 0..50 {
            let out=d.process([0.25,-0.25],48000.0);
            for v in out {assert!(v.is_finite());assert!(v.abs()<=1.0);}
        }
    }
}
