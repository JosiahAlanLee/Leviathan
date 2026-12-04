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
    #[test]fn off_model_is_passthrough_for_any_rate(){
        let mut t=CrtSpeaker::new(CrtModel::Off);
        for rate in [0.0,8000.0,48000.0,384000.0,f32::NAN,f32::INFINITY]{
            let out=t.process([1.7,-2.3],rate);
            assert_eq!(out,[1.7,-2.3]);
        }
    }
    #[test]fn outputs_stay_finite_and_bounded_across_rates(){
        for model in [CrtModel::Bedroom13Inch,CrtModel::Trinitron20Inch]{
            for rate in [0.0,8000.0,44100.0,48000.0,192000.0,384000.0,f32::NAN,f32::INFINITY]{
                let mut t=CrtSpeaker::new(model);
                for i in 0..200{
                    let x=(i as f32*0.17).sin();
                    let out=t.process([x,-x],rate);
                    assert!(out.iter().all(|v|v.is_finite()),"rate={rate} i={i} out={out:?}");
                    assert!(out.iter().all(|v|v.abs()<=1.0),"rate={rate} i={i} out={out:?}");
                }
            }
        }
    }
    #[test]fn non_finite_inputs_are_sanitized(){
        for model in [CrtModel::Bedroom13Inch,CrtModel::Trinitron20Inch]{
            let mut t=CrtSpeaker::new(model);
            let out=t.process([f32::NAN,f32::INFINITY],48000.0);
            assert!(out.iter().all(|v|v.is_finite()));
            let out=t.process([f32::NEG_INFINITY,f32::NAN],48000.0);
            assert!(out.iter().all(|v|v.is_finite()));
        }
    }
    #[test]fn out_of_range_inputs_are_clamped_to_same_as_clamped_input(){
        for model in [CrtModel::Bedroom13Inch,CrtModel::Trinitron20Inch]{
            let mut a=CrtSpeaker::new(model);let mut b=CrtSpeaker::new(model);
            let (out_a,out_b)=(a.process([1.0e30,-1.0e30],48000.0),b.process([8.0,-8.0],48000.0));
            assert_eq!(out_a,out_b);
        }
    }
    #[test]fn same_model_and_inputs_are_deterministic(){
        let mut a=CrtSpeaker::new(CrtModel::Trinitron20Inch);
        let mut b=CrtSpeaker::new(CrtModel::Trinitron20Inch);
        for i in 0..500{
            let x=(i as f32*0.11).sin();
            assert_eq!(a.process([x,-x],48000.0),b.process([x,-x],48000.0));
        }
    }
    #[test]fn reset_restores_fresh_state(){
        let mut fresh=CrtSpeaker::new(CrtModel::Trinitron20Inch);
        let mut used=CrtSpeaker::new(CrtModel::Trinitron20Inch);
        for i in 0..300{let x=(i as f32*0.13).sin();used.process([x,-x],48000.0);}
        used.reset();
        for i in 0..300{
            let x=(i as f32*0.13).sin();
            assert_eq!(used.process([x,-x],48000.0),fresh.process([x,-x],48000.0));
        }
    }
    #[test]fn rate_change_resets_state(){
        let mut a=CrtSpeaker::new(CrtModel::Bedroom13Inch);
        let mut fresh=CrtSpeaker::new(CrtModel::Bedroom13Inch);
        for i in 0..200{let x=(i as f32*0.07).sin();a.process([x,-x],48000.0);}
        let changed=a.process([0.3,0.3],96000.0);
        let fresh_out=fresh.process([0.3,0.3],96000.0);
        assert_eq!(changed,fresh_out);
    }
    #[test]fn model_getter_reflects_set_model(){
        let mut t=CrtSpeaker::new(CrtModel::Off);
        assert_eq!(t.model(),CrtModel::Off);
        t.set_model(CrtModel::Bedroom13Inch);
        assert_eq!(t.model(),CrtModel::Bedroom13Inch);
        t.set_model(CrtModel::Trinitron20Inch);
        assert_eq!(t.model(),CrtModel::Trinitron20Inch);
    }
    #[test]fn same_model_set_preserves_state(){
        let mut a=CrtSpeaker::new(CrtModel::Trinitron20Inch);
        let mut b=a.clone();
        for i in 0..50{let x=(i as f32*0.19).sin();a.process([x,-x],48000.0);b.process([x,-x],48000.0);}
        a.set_model(CrtModel::Trinitron20Inch);
        assert_eq!(a.process([0.4,0.1],48000.0),b.process([0.4,0.1],48000.0));
    }
    #[test]fn reflection_state_persists_across_calls(){
        let mut t=CrtSpeaker::new(CrtModel::Trinitron20Inch);
        let mut outputs=Vec::new();
        for _ in 0..100{outputs.push(t.process([0.5,0.5],48000.0));}
        let all_equal=outputs.windows(2).all(|w|w[0]==w[1]);
        assert!(!all_equal);
    }
    #[test]fn mono_model_output_is_identical_on_both_channels(){
        let mut t=CrtSpeaker::new(CrtModel::Bedroom13Inch);
        for i in 0..500{
            let x=(i as f32*0.23).sin();
            let out=t.process([x,-x],44100.0);
            assert_eq!(out[0],out[1]);
        }
    }
    #[test]fn stereo_model_outputs_differ_for_unbalanced_input(){
        let mut t=CrtSpeaker::new(CrtModel::Trinitron20Inch);
        let mut saw_difference=false;
        for i in 0..100{
            let x=(i as f32*0.29).sin();
            let out=t.process([x,0.0],48000.0);
            if out[0]!=out[1]{saw_difference=true;}
        }
        assert!(saw_difference);
    }
}
