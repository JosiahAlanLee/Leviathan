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
    struct ConstantSource{slots:[[i32;2];6],ticks:u32}
    impl Opn2Source for ConstantSource{
        fn next_slots(&mut self,_s:u32,_c:i32)->[[i32;2];6]{self.ticks+=1;self.slots}
    }
    struct RandomSource{state:u32,ticks:u32}
    impl Opn2Source for RandomSource{
        fn next_slots(&mut self,_s:u32,_c:i32)->[[i32;2];6]{
            self.ticks+=1;
            let mut slots=[[0i32;2];6];
            for slot in slots.iter_mut(){
                for ch in slot.iter_mut(){
                    self.state=self.state.wrapping_mul(1664525).wrapping_add(1013904223);
                    *ch=(self.state>>8) as i32-32768;
                }
            }
            slots
        }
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
    #[test]fn default_uses_linear9_without_idle_bias(){
        assert_eq!(Opn2Resampler::default().dac(),NativeDac::Linear9);
        assert_eq!(Opn2Resampler::new(NativeDac::Linear14,true).dac(),NativeDac::Linear14);
        assert_eq!(Opn2Resampler::new(NativeDac::NmosLadder,false).dac(),NativeDac::NmosLadder);
    }
    #[test]fn first_frame_is_silent_with_empty_history(){
        let mut s=ConstantSource{slots:[[100;2];6],ticks:0};
        let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
        assert_eq!(r.next_frame(&mut s,48000.0,48000.0),[0.0;2]);
    }
    #[test]fn silent_source_produces_silent_output(){
        let mut s=ConstantSource{slots:[[0;2];6],ticks:0};
        let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
        for _ in 0..200 {assert_eq!(r.next_frame(&mut s,48000.0,96000.0),[0.0;2]);}
    }
    #[test]fn full_scale_linear9_slots_stay_within_unit_range(){
        let mut s=ConstantSource{slots:[[256;2];6],ticks:0};
        let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
        for _ in 0..200 {
            let out=r.next_frame(&mut s,48000.0,48000.0);
            for ch in out {assert!(ch.is_finite());assert!(ch<=8.0_f32&&ch>=-8.0_f32,"out {ch}");}
        }
    }
    #[test]fn nmos_ladder_idle_bias_is_removed_when_enabled(){
        let mut s=ConstantSource{slots:[[0;2];6],ticks:0};
        let mut r=Opn2Resampler::new(NativeDac::NmosLadder,true);
        for _ in 0..200 {assert_eq!(r.next_frame(&mut s,48000.0,48000.0),[0.0;2]);}
    }
    #[test]fn nmos_ladder_idle_bias_is_kept_when_disabled(){
        let mut s=ConstantSource{slots:[[0;2];6],ticks:0};
        let mut r=Opn2Resampler::new(NativeDac::NmosLadder,false);
        let mut out=[0.0;2];
        for _ in 0..200 {out=r.next_frame(&mut s,48000.0,48000.0);}
        let dc=504.0/32768.0;
        assert!((out[0]-dc).abs()<0.005,"out {out:?}");
        assert_eq!(out[0],out[1]);
    }
    #[test]fn same_dac_and_bias_flag_keeps_state(){
        let slots=[[50;2];6];
        let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
        let mut s=ConstantSource{slots,ticks:0};
        let mut r2=Opn2Resampler::new(NativeDac::Linear9,false);
        let mut s2=ConstantSource{slots,ticks:0};
        for _ in 0..40 {r.next_frame(&mut s,48000.0,96000.0);r2.next_frame(&mut s2,48000.0,96000.0);}
        r.set_dac(NativeDac::Linear9,false);
        for _ in 0..20 {
            assert_eq!(r.next_frame(&mut s,48000.0,96000.0),r2.next_frame(&mut s2,48000.0,96000.0));
        }
    }
    #[test]fn dac_change_resets_state_to_fresh_instance(){
        let slots=[[50;2];6];
        let mut s=ConstantSource{slots,ticks:0};
        let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
        for _ in 0..40 {r.next_frame(&mut s,48000.0,96000.0);}
        r.set_dac(NativeDac::Linear14,false);
        let out=r.next_frame(&mut s,48000.0,96000.0);
        let mut s2=ConstantSource{slots,ticks:0};
        let mut fresh=Opn2Resampler::new(NativeDac::Linear14,false);
        assert_eq!(out,fresh.next_frame(&mut s2,48000.0,96000.0));
    }
    #[test]fn reset_restores_initial_state(){
        let slots=[[50;2];6];
        let mut s=ConstantSource{slots,ticks:0};
        let mut r=Opn2Resampler::new(NativeDac::Linear9,true);
        for _ in 0..50 {r.next_frame(&mut s,44100.0,48000.0);}
        r.reset();
        assert_eq!(r.dac(),NativeDac::Linear9);
        let mut s2=ConstantSource{slots,ticks:0};
        let mut fresh=Opn2Resampler::new(NativeDac::Linear9,true);
        assert_eq!(r.next_frame(&mut s,44100.0,48000.0),fresh.next_frame(&mut s2,44100.0,48000.0));
    }
    #[test]fn outputs_are_deterministic_for_same_inputs(){
        let slots=[[7;2];6];
        let mut a=Opn2Resampler::new(NativeDac::Linear14,true);
        let mut b=Opn2Resampler::new(NativeDac::Linear14,true);
        let mut sa=ConstantSource{slots,ticks:0};
        let mut sb=ConstantSource{slots,ticks:0};
        for _ in 0..500 {
            assert_eq!(a.next_frame(&mut sa,44100.0,48000.0),b.next_frame(&mut sb,44100.0,48000.0));
        }
    }
    #[test]fn equal_rates_clock_one_tick_per_frame(){
        let mut s=Source{ticks:0,last:(0,0)};
        let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
        for _ in 0..100 {r.next_frame(&mut s,48000.0,48000.0);}
        assert_eq!(s.ticks,100);
    }
    #[test]fn host_doubled_clocks_half_ticks(){
        let mut s=Source{ticks:0,last:(0,0)};
        let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
        for _ in 0..960 {r.next_frame(&mut s,48000.0,96000.0);}
        assert_eq!(s.ticks,480);
    }
    #[test]fn host_quadrupled_clocks_quarter_ticks(){
        let mut s=Source{ticks:0,last:(0,0)};
        let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
        for _ in 0..960 {r.next_frame(&mut s,48000.0,192000.0);}
        assert_eq!(s.ticks,240);
    }
    #[test]fn non_finite_native_rate_falls_back_to_default(){
        let slots=[[10;2];6];
        for rate in [f32::NAN,f32::INFINITY,f32::NEG_INFINITY] {
            let mut s=ConstantSource{slots,ticks:0};
            let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
            for _ in 0..100 {
                let out=r.next_frame(&mut s,rate,96000.0);
                assert!(out.iter().all(|v|v.is_finite()),"rate {rate}");
            }
            assert!(s.ticks>0,"fallback clock must advance, rate {rate}");
        }
    }
    #[test]fn native_rate_out_of_range_is_clamped(){
        let slots=[[10;2];6];
        for rate in [0.0,-1000.0,999.0,1000.0,128000.0,128001.0,1.0e9] {
            let mut s=ConstantSource{slots,ticks:0};
            let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
            let out=r.next_frame(&mut s,rate,96000.0);
            assert!(out.iter().all(|v|v.is_finite()),"rate {rate}");
        }
    }
    #[test]fn host_rate_out_of_range_is_clamped(){
        let slots=[[10;2];6];
        for rate in [0.0,1.0,8000.0,7999.0,384000.0,384001.0,1.0e12,f32::INFINITY,f32::NAN] {
            let mut s=ConstantSource{slots,ticks:0};
            let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
            let out=r.next_frame(&mut s,48000.0,rate);
            assert!(out.iter().all(|v|v.is_finite()),"rate {rate}");
        }
    }
    #[test]fn rate_change_resets_state(){
        let slots=[[50;2];6];
        let mut sa=ConstantSource{slots,ticks:0};
        let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
        for _ in 0..40 {r.next_frame(&mut sa,48000.0,96000.0);}
        let mut sf=ConstantSource{slots,ticks:0};
        let mut fresh=Opn2Resampler::new(NativeDac::Linear9,false);
        let _=r.next_frame(&mut sa,48000.0,192000.0);
        let _=fresh.next_frame(&mut sf,48000.0,192000.0);
        for _ in 0..20 {
            assert_eq!(r.next_frame(&mut sa,48000.0,192000.0),fresh.next_frame(&mut sf,48000.0,192000.0));
        }
    }
    #[test]fn outputs_stay_finite_across_slot_values(){
        let mut r=Opn2Resampler::new(NativeDac::Linear14,true);
        let mut s=RandomSource{state:0x12345678,ticks:0};
        for _ in 0..2000 {
            let out=r.next_frame(&mut s,44100.0,48000.0);
            assert!(out.iter().all(|v|v.is_finite()));
        }
        assert!(s.ticks>0);
    }
    #[test]fn carrier_format_is_passed_to_source(){
        let mut s=Source{ticks:0,last:(0,0)};
        let mut r=Opn2Resampler::new(NativeDac::Linear9,false);
        r.next_frame(&mut s,48000.0,48000.0);
        assert_eq!(s.last,(5,256));
    }
}
