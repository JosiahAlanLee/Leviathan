//! Independently usable, deliberately colored consumer TV speaker models.
//! Nominal acoustic approximations from the submitted Genesis patch.
use crate::genesis_filter::{finite_input,flush,sample_rate,soft_tanh,svf_g,Svf};
// 2.60 ms at 384 kHz is 998 samples; do not shorten reflections at high rates.
const N:usize=1024;
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum CrtModel{#[default]Off,Bedroom13Inch,Trinitron20Inch}
#[derive(Clone,Debug)]
pub struct CrtSpeaker{
    model:CrtModel,hp:[Svf;2],mid:[Svf;2],bite:[Svf;2],lp:[Svf;2],
    reflections:[[f32;N];2],pos:usize,rate:f32,
}
impl Default for CrtSpeaker{fn default()->Self{Self::new(CrtModel::Off)}}
impl CrtSpeaker{
    pub fn new(model:CrtModel)->Self{Self{model,hp:[Svf::default();2],mid:[Svf::default();2],
        bite:[Svf::default();2],lp:[Svf::default();2],reflections:[[0.0;N];2],pos:0,rate:0.0}}
    pub fn model(&self)->CrtModel{self.model}
    pub fn reset(&mut self){*self=Self::new(self.model);}
    pub fn set_model(&mut self,model:CrtModel){if self.model!=model{*self=Self::new(model);}}
    pub fn process(&mut self,frame:[f32;2],host_rate:f32)->[f32;2]{
        if self.model==CrtModel::Off{return frame;}
        let sr=sample_rate(host_rate);if self.rate!=sr{self.reset();self.rate=sr;}
        let [l,r]=frame.map(finite_input);
        let mono=self.model==CrtModel::Bedroom13Inch;
        let inputs=if mono{[(l+r)*0.5,0.0]}else{[0.78*l+0.22*r,0.78*r+0.22*l]};
        let (hp,mid,bite,lp,kh,km,kb,kl,drive,gain,midmix,bitemix,d1,d2,c1,c2,outdrive)=if mono{
            (150.0,950.0,2900.0,5900.0,1.0/1.22,1.0/1.35,1.0/1.55,1.0/0.72,
             1.38,0.86,0.36,0.48,0.00092,0.00215,0.13,0.08,1.08)
        }else{
            (108.0,1100.0,3250.0,7500.0,1.0/1.12,1.0/1.15,1.0/1.35,1.0/0.71,
             1.22,0.90,0.24,0.34,0.00125,0.00260,0.09,0.06,1.05)
        };
        let (gh,gm,gb,gl)=(svf_g(hp,sr),svf_g(mid,sr),svf_g(bite,sr),svf_g(lp,sr));
        let d1=((d1*sr) as usize).clamp(1,N-2);
        let d2=((d2*sr) as usize).clamp(2,N-1);
        let mut out=[0.0;2];
        for ch in 0..if mono{1}else{2}{
            let amp=soft_tanh(drive*inputs[ch])*gain;
            let h=self.hp[ch].step(amp,gh,kh).2;
            let m=self.mid[ch].step(h,gm,km).1;
            let b=self.bite[ch].step(h,gb,kb).1;
            let cone=self.lp[ch].step(h+midmix*km*m+bitemix*kb*b,gl,kl).0;
            let history=&mut self.reflections[ch];
            let y=flush(cone-c1*history[self.pos.wrapping_sub(d1)&(N-1)]+c2*history[self.pos.wrapping_sub(d2)&(N-1)]);
            history[self.pos]=y;out[ch]=soft_tanh(outdrive*y);
        }
        self.pos=(self.pos+1)&(N-1);if mono{out[1]=out[0];}out
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn mono_is_equal_weight_and_stereo_is_symmetric(){
        for mode in [CrtModel::Bedroom13Inch,CrtModel::Trinitron20Inch]{
            let mut a=CrtSpeaker::new(mode);let mut b=a.clone();
            for i in 0..3000{
                let x=if i%32<16{0.4}else{-0.4};
                let p=a.process([x,0.0],48000.0);let q=b.process([0.0,x],48000.0);
                assert_eq!(p,[q[1],q[0]]);
                if mode==CrtModel::Bedroom13Inch{assert_eq!(p[0],p[1]);}
            }
        }
        let mut m=CrtSpeaker::new(CrtModel::Bedroom13Inch);
        for _ in 0..100{assert_eq!(m.process([0.5,-0.5],48000.0),[0.0;2]);}
    }
    #[test]fn bypass_and_rate_change_are_safe(){
        let mut t=CrtSpeaker::new(CrtModel::Trinitron20Inch);
        for rate in [8000.0,48000.0,192000.0,384000.0,f32::NAN]{
            for _ in 0..2000{assert!(t.process([0.5,-0.25],rate).iter().all(|x|x.is_finite()));}
        }
        t.set_model(CrtModel::Off);assert_eq!(t.process([1.4,-0.2],48000.0),[1.4,-0.2]);
        t.set_model(CrtModel::Trinitron20Inch);assert_eq!(t.process([0.0;2],48000.0),[0.0;2]);
    }
}
