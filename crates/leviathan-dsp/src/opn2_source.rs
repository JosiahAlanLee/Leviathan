//! Source/converter boundary: six native OPN2 channel slots, then selected
//! DAC, then a standalone resampler. No board/speaker or rack dependency.
use crate::{genesis_dac::NativeDac,genesis_filter::sample_rate,polyphase::{output_kernel,PHASES,TAPS}};

/// A register engine supplies slots once per native tick and advances its
/// own timers. The carrier format is selected before the carrier sum.
pub trait Opn2Source {
    fn next_slots(&mut self, right_shift:u32, clip_max:i32)->[[i32;2];6];
}

/// Allocation-free native-rate to host-rate reconstruction. Zero history
/// avoids clocking ahead on startup. Idle offset removal is an explicit option.
#[derive(Clone,Debug)]
pub struct Opn2Resampler {
    ring:[[f32;2];TAPS], pos:usize, phase:u64, source_rate:f32, host_rate:f32,
    dac:NativeDac, remove_idle_bias:bool,
}
impl Default for Opn2Resampler {
    fn default()->Self{Self::new(NativeDac::Linear9,false)}
}
impl Opn2Resampler {
    pub const fn new(dac:NativeDac,remove_idle_bias:bool)->Self{
        Self{ring:[[0.0;2];TAPS],pos:0,phase:0,source_rate:0.0,host_rate:0.0,dac,remove_idle_bias}
    }
    pub fn reset(&mut self){*self=Self::new(self.dac,self.remove_idle_bias);}
    pub fn set_dac(&mut self,dac:NativeDac,remove_idle_bias:bool){
        if self.dac!=dac||self.remove_idle_bias!=remove_idle_bias{*self=Self::new(dac,remove_idle_bias);}
    }
    pub fn dac(&self)->NativeDac{self.dac}
    pub fn next_frame<S:Opn2Source>(&mut self,source:&mut S,native_rate:f32,host_rate:f32)->[f32;2]{
        let host=sample_rate(host_rate);
        let chip=if native_rate.is_finite(){native_rate.clamp(1000.0,128000.0)}else{7670453.0/144.0};
        if self.source_rate!=chip||self.host_rate!=host{self.reset();self.source_rate=chip;self.host_rate=host;}
        let kernel=output_kernel(chip,host);
        let scaled=self.phase as f32*(PHASES as f32/4294967296.0);
        let p=(scaled as usize).min(PHASES-1);
        let alpha=(scaled-p as f32).clamp(0.0,1.0);
        let newest=self.pos.wrapping_sub(1)&(TAPS-1);
        let mut out=[0.0;2];
        for k in 0..TAPS{
            let weight=kernel[p][k]+alpha*(kernel[p+1][k]-kernel[p][k]);
            let frame=self.ring[newest.wrapping_sub(k)&(TAPS-1)];
            for ch in 0..2{out[ch]+=frame[ch]*weight;}
        }
        self.phase+=((chip as f64/host as f64)*4294967296.0).max(1.0) as u64;
        let ticks=(self.phase>>32) as usize;
        self.phase&=0xffff_ffff;
        let (shift,clip)=self.dac.carrier_format();
        for _ in 0..ticks{
            let raw=self.dac.convert(source.next_slots(shift,clip));
            let raw=if self.remove_idle_bias{self.dac.remove_idle_bias(raw)}else{raw};
            self.ring[self.pos]=raw.map(|x|x as f32/32768.0);
            self.pos=(self.pos+1)&(TAPS-1);
        }
        out
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    struct Source{ticks:u32,last:(u32,i32)}
    impl Opn2Source for Source{
        fn next_slots(&mut self,s:u32,c:i32)->[[i32;2];6]{self.ticks+=1;self.last=(s,c);[[0;2];6]}
    }
    #[test]fn source_clocks_and_conversion_are_separate(){
        let mut s=Source{ticks:0,last:(0,0)};
        let mut r=Opn2Resampler::new(NativeDac::NmosLadder,true);
        for _ in 0..96000 {assert_eq!(r.next_frame(&mut s,48000.0,96000.0),[0.0;2]);}
        assert_eq!(s.ticks,48000);assert_eq!(s.last,(5,256));
        r.set_dac(NativeDac::Linear14,false);
        for _ in 0..4{r.next_frame(&mut s,48000.0,96000.0);}
        assert_eq!(s.ticks,48002);assert_eq!(s.last,(0,8191));
    }
}
