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
}
